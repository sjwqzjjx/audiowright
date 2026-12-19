// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 表结构 v6：单句换声音、云端花费；渲染候选带上声音解析与情绪需要的字段。

mod common;

use aw_project::{
    CLOUD_PROFILE_VOLC, Emotion, Project, ReadyInfo, SCHEMA_VERSION, SegmentKind, SegmentStatus,
};
use rusqlite::Connection;

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn open_sample() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    (dir, p)
}

/// 第一章（“开始”）的句子。
fn first_chapter(p: &Project) -> Vec<aw_project::SegmentInfo> {
    let ch = p.chapters().unwrap();
    let body = ch.iter().find(|c| c.title.contains("开始")).unwrap();
    p.segments(body.id, 0, 100).unwrap()
}

fn ready(p: &Project, id: i64, profile: &str) {
    let rev = p.candidate(id).unwrap().rev;
    let info = ReadyInfo {
        render_key: Some(format!("k{id}")),
        model_id: Some("m".into()),
        model_profile: Some(profile.into()),
        duration_ms: 100,
    };
    assert!(p.mark_ready(id, rev, &info).unwrap());
}

#[test]
fn migrate_v5_to_v6() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    {
        let conn = Connection::open(path.join("project.sqlite")).unwrap();
        conn.execute_batch(
            "ALTER TABLE segment DROP COLUMN voice_override;
             ALTER TABLE book DROP COLUMN cloud_spent_micro;
             ALTER TABLE book DROP COLUMN cloud_limit_micro;
             UPDATE schema_version SET version = 5;",
        )
        .unwrap();
    }
    drop(Project::open(&path).unwrap());
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    let v: u32 = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(SCHEMA_VERSION, 6);
    assert_eq!(v, 6);
    assert!(columns(&conn, "segment").contains(&"voice_override".to_string()));
    let book = columns(&conn, "book");
    assert!(book.contains(&"cloud_spent_micro".to_string()));
    assert!(book.contains(&"cloud_limit_micro".to_string()));
}

#[test]
fn voice_override_marks_stale_only_when_changed() {
    let (_d, p) = open_sample();
    let segs = first_chapter(&p);
    let s = segs
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    ready(&p, s.id, "p1");
    let rev0 = p.candidate(s.id).unwrap().rev;
    assert_eq!(
        p.set_segment_voice_override(s.id, Some(" volc:BV001_streaming "))
            .unwrap(),
        1
    );
    let c = p.candidate(s.id).unwrap();
    assert_eq!(c.voice_override.as_deref(), Some("volc:BV001_streaming"));
    assert_eq!(c.status, SegmentStatus::Stale);
    assert_eq!(c.rev, rev0 + 1);
    assert_eq!(
        p.segment(s.id).unwrap().voice_override.as_deref(),
        Some("volc:BV001_streaming")
    );
    // 同值不置过时
    assert_eq!(
        p.set_segment_voice_override(s.id, Some("volc:BV001_streaming"))
            .unwrap(),
        0
    );
    assert_eq!(p.candidate(s.id).unwrap().rev, rev0 + 1);
    // 空串视为清除
    assert_eq!(p.set_segment_voice_override(s.id, Some("")).unwrap(), 1);
    assert_eq!(p.candidate(s.id).unwrap().voice_override, None);
    // 停顿句不能设声音
    let pause = segs.iter().find(|s| s.kind == SegmentKind::Pause).unwrap();
    assert!(
        p.set_segment_voice_override(pause.id, Some("qwen3:vivian"))
            .is_err()
    );
    assert!(
        p.set_segment_voice_override(999_999, Some("qwen3:vivian"))
            .is_err()
    );
}

#[test]
fn candidate_carries_emotion_and_narrator_flag() {
    let (_d, p) = open_sample();
    let segs = first_chapter(&p);
    let d = segs
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    let c = p.candidate(d.id).unwrap();
    assert!(c.is_narrator, "新建项目所有句子都归旁白");
    assert_eq!(c.emotion, None);
    assert_eq!(c.intensity, None);
    let cid = p
        .add_character(
            "张三",
            aw_project::Gender::Male,
            aw_project::AgeGroup::Adult,
        )
        .unwrap();
    p.set_segment_speaker(d.id, cid).unwrap();
    p.set_segment_emotion(d.id, Emotion::Angry, 0.9).unwrap();
    p.set_character_voice(cid, Some("qwen3:eric")).unwrap();
    let c = p.candidate(d.id).unwrap();
    assert!(!c.is_narrator);
    assert_eq!(c.emotion, Some(Emotion::Angry));
    assert!((c.intensity.unwrap() - 0.9).abs() < 1e-6);
    assert_eq!(c.character_voice.as_deref(), Some("qwen3:eric"));
}

#[test]
fn cloud_spend_roundtrip() {
    let (_d, p) = open_sample();
    let s = p.cloud_spend().unwrap();
    assert_eq!((s.spent_micro, s.limit_micro), (0, None));
    p.add_cloud_spent(1500).unwrap();
    p.add_cloud_spent(500).unwrap();
    p.set_cloud_spend_limit(Some(10_000)).unwrap();
    let s = p.cloud_spend().unwrap();
    assert_eq!((s.spent_micro, s.limit_micro), (2000, Some(10_000)));
    p.set_cloud_spend_limit(None).unwrap();
    p.reset_cloud_spent().unwrap();
    let s = p.cloud_spend().unwrap();
    assert_eq!((s.spent_micro, s.limit_micro), (0, None));
}

#[test]
fn profile_change_skips_cloud_segments() {
    let (_d, p) = open_sample();
    let segs = first_chapter(&p);
    let speakable: Vec<_> = segs
        .iter()
        .filter(|s| s.kind != SegmentKind::Pause)
        .collect();
    ready(&p, speakable[0].id, "p1");
    ready(&p, speakable[1].id, CLOUD_PROFILE_VOLC);
    assert_eq!(p.mark_stale_unless_profile("p2").unwrap(), 1);
    assert_eq!(
        p.candidate(speakable[0].id).unwrap().status,
        SegmentStatus::Stale
    );
    assert_eq!(
        p.candidate(speakable[1].id).unwrap().status,
        SegmentStatus::Ready
    );
}

#[test]
fn unready_voice_rows_skip_ready_and_pause() {
    let (_d, p) = open_sample();
    let mut all = 0;
    p.for_each_unready_voice_row(&mut |_| all += 1).unwrap();
    let segs = first_chapter(&p);
    let d = segs
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    ready(&p, d.id, "p1");
    p.set_segment_voice_override(
        segs.iter()
            .find(|s| s.kind == SegmentKind::Narration)
            .unwrap()
            .id,
        Some("volc:BV002_streaming"),
    )
    .unwrap();
    let mut rows = Vec::new();
    p.for_each_unready_voice_row(&mut |r| rows.push(r)).unwrap();
    assert_eq!(rows.len(), all - 1);
    assert!(rows.iter().all(|r| r.kind != SegmentKind::Pause));
    assert_eq!(
        rows.iter()
            .filter(|r| r.voice_override.as_deref() == Some("volc:BV002_streaming"))
            .count(),
        1
    );
    assert!(rows.iter().any(|r| r.is_narrator));
}
