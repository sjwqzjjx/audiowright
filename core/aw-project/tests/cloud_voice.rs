// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 表结构 v7：单句换声音、云端花费；渲染候选带上声音解析与情绪需要的字段。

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

/// 旧版本已有的数据：句子（含 v5 的情绪、强度、锁定）、角色、草稿角色。
type Snapshot = (
    Vec<(i64, String, i64, String, Option<String>, Option<f64>, i64)>,
    Vec<(i64, String, Option<String>)>,
    Vec<(String, String)>,
);

fn snapshot(conn: &Connection, with_merge: bool) -> Snapshot {
    let segs = conn
        .prepare(
            "SELECT id, text_raw, rev, status, emotion, intensity, speaker_locked
             FROM segment ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let chars = conn
        .prepare("SELECT id, name, voice_id FROM character ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let merge = if with_merge {
        "merge_into_json"
    } else {
        "'[]'"
    };
    let drafts = conn
        .prepare(&format!(
            "SELECT name, {merge} FROM casting_draft_character ORDER BY name"
        ))
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    (segs, chars, drafts)
}

/// 新建项目，写入一些 v5/v6 就有的数据，再退回到 `version` 的样子。
fn downgrade(path: &std::path::Path, version: u32) -> Snapshot {
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute_batch(
        "UPDATE segment SET emotion = 'angry', intensity = 0.9, speaker_locked = 1
           WHERE id = (SELECT MIN(id) FROM segment);
         UPDATE character SET voice_id = 'qwen3:ryan';
         INSERT INTO casting_draft_character (name, gender, age, merge_into_json)
           VALUES ('张三', 'male', 'adult', '[\"三哥\"]');
         ALTER TABLE casting_job DROP COLUMN plan_version;
         DROP TRIGGER IF EXISTS casting_lock_changed;
         DROP TABLE casting_redo_chapter;
         ALTER TABLE chapter DROP COLUMN casting_epoch;
         ALTER TABLE segment DROP COLUMN voice_override;
         ALTER TABLE book DROP COLUMN cloud_spent_micro;
         ALTER TABLE book DROP COLUMN cloud_limit_micro;
         ALTER TABLE book DROP COLUMN narration_mode;
         ALTER TABLE book DROP COLUMN casting_consent_host;",
    )
    .unwrap();
    if version < 6 {
        conn.execute_batch(
            "UPDATE casting_draft_character SET merge_into_json = '[]';
             ALTER TABLE casting_draft_character DROP COLUMN merge_into_json;",
        )
        .unwrap();
    }
    conn.execute("UPDATE schema_version SET version = ?1", [version])
        .unwrap();
    snapshot(&conn, version >= 6)
}

#[test]
fn migrate_v5_and_v6_to_v7_keep_data() {
    assert_eq!(SCHEMA_VERSION, 16);
    for from in [5, 6] {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = common::create(dir.path(), common::SAMPLE);
        let before = downgrade(&path, from);
        assert!(!before.0.is_empty() && !before.2.is_empty());
        drop(Project::open(&path).unwrap());
        let conn = Connection::open(path.join("project.sqlite")).unwrap();
        let v: u32 = conn
            .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION, "从 v{from} 升级");
        assert_eq!(snapshot(&conn, true), before, "从 v{from} 升级不丢数据");
        assert!(columns(&conn, "segment").contains(&"voice_override".to_string()));
        let (spent, limit): (i64, Option<i64>) = conn
            .query_row(
                "SELECT cloud_spent_micro, cloud_limit_micro FROM book",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((spent, limit), (0, None));
        let overrides: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM segment WHERE voice_override IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(overrides, 0);
    }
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
