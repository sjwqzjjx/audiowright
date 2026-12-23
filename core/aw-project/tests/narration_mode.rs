// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 表结构 v8：书的朗读模式（单人 / 多人）与云端选角的首次发送确认（设计 §10.3、§11-6）。

mod common;

use aw_project::{
    AgeGroup, Gender, NarrationMode, Project, ReadyInfo, SCHEMA_VERSION, SegmentKind, SegmentStatus,
};
use rusqlite::Connection;

fn open_sample() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    (dir, path)
}

fn first_chapter(p: &Project) -> Vec<aw_project::SegmentInfo> {
    let ch = p.chapters().unwrap();
    let body = ch.iter().find(|c| c.title.contains("开始")).unwrap();
    p.segments(body.id, 0, 100).unwrap()
}

fn ready(p: &Project, id: i64) {
    let rev = p.candidate(id).unwrap().rev;
    let info = ReadyInfo {
        render_key: Some(format!("k{id}")),
        model_id: Some("m".into()),
        model_profile: Some("p".into()),
        duration_ms: 100,
    };
    assert!(p.mark_ready(id, rev, &info).unwrap());
}

#[test]
fn new_book_is_single_without_consent() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    assert_eq!(p.narration_mode().unwrap(), NarrationMode::Single);
    assert_eq!(p.casting_consent_host().unwrap(), None);
}

#[test]
fn consent_host_roundtrip_and_clear() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    p.set_casting_consent_host(Some("llm.example.com")).unwrap();
    assert_eq!(
        p.casting_consent_host().unwrap().as_deref(),
        Some("llm.example.com")
    );
    p.set_casting_consent_host(Some("  ")).unwrap();
    assert_eq!(p.casting_consent_host().unwrap(), None);
    p.set_casting_consent_host(Some("a.example.org")).unwrap();
    p.set_casting_consent_host(None).unwrap();
    assert_eq!(p.casting_consent_host().unwrap(), None);
}

/// 切模式：已就绪的台词句置过时（声音 / 情绪会变），旁白句不动；模式没变不动句子。
#[test]
fn switching_mode_marks_ready_dialogue_stale() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    let segs = first_chapter(&p);
    for s in &segs {
        if s.kind != SegmentKind::Pause {
            ready(&p, s.id);
        }
    }
    let dialogue: Vec<i64> = segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert!(!dialogue.is_empty());
    assert_eq!(p.set_narration_mode(NarrationMode::Single).unwrap(), 0);
    let n = p.set_narration_mode(NarrationMode::Multi).unwrap();
    assert_eq!(n as usize, dialogue.len());
    assert_eq!(p.narration_mode().unwrap(), NarrationMode::Multi);
    for s in first_chapter(&p) {
        let want = if dialogue.contains(&s.id) {
            SegmentStatus::Stale
        } else if s.kind == SegmentKind::Pause {
            s.status
        } else {
            SegmentStatus::Ready
        };
        assert_eq!(s.status, want, "句子 {}", s.text_raw);
    }
}

fn drop_columns(conn: &Connection, version: u32) {
    conn.execute_batch(
        "ALTER TABLE casting_job DROP COLUMN plan_version;
         DROP TRIGGER IF EXISTS casting_lock_changed;
         DROP TABLE casting_redo_chapter;
         ALTER TABLE chapter DROP COLUMN casting_epoch;
         ALTER TABLE book DROP COLUMN narration_mode;
         ALTER TABLE book DROP COLUMN casting_consent_host;",
    )
    .unwrap();
    if version < 7 {
        conn.execute_batch(
            "ALTER TABLE segment DROP COLUMN voice_override;
             ALTER TABLE book DROP COLUMN cloud_spent_micro;
             ALTER TABLE book DROP COLUMN cloud_limit_micro;",
        )
        .unwrap();
    }
    if version < 6 {
        conn.execute_batch("ALTER TABLE casting_draft_character DROP COLUMN merge_into_json;")
            .unwrap();
    }
    if version < 5 {
        conn.execute_batch(
            "DROP TABLE casting_draft; DROP TABLE casting_draft_character; DROP TABLE casting_job;
             ALTER TABLE segment DROP COLUMN emotion; ALTER TABLE segment DROP COLUMN intensity;
             ALTER TABLE segment DROP COLUMN speaker_locked;
             ALTER TABLE character DROP COLUMN aliases_json; ALTER TABLE character DROP COLUMN gender;
             ALTER TABLE character DROP COLUMN age; ALTER TABLE character DROP COLUMN description;
             ALTER TABLE character DROP COLUMN is_narrator;",
        )
        .unwrap();
    }
    conn.execute("UPDATE schema_version SET version = ?1", [version])
        .unwrap();
}

type Snap = (
    Vec<(i64, i64, String, Option<i64>, i64, String)>,
    Vec<(i64, String, Option<String>)>,
    Option<String>,
);

fn snapshot(conn: &Connection) -> Snap {
    let segs = conn
        .prepare(
            "SELECT id, chapter_id, text_raw, character_id, rev, status FROM segment ORDER BY id",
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
    let voice = conn
        .query_row("SELECT default_voice_id FROM book", [], |r| r.get(0))
        .unwrap();
    (segs, chars, voice)
}

/// 从 v4、v5、v6、v7 升到当前版本：没有角色说话的书是单人，已有角色台词的书是多人。
#[test]
fn migrate_v4_to_v7_into_v8_keep_data() {
    assert_eq!(SCHEMA_VERSION, 16);
    for from in [4, 5, 6, 7] {
        for with_cast in [false, true] {
            let (_dir, path) = open_sample();
            {
                let p = Project::open(&path).unwrap();
                p.set_default_voice_id(Some("qwen3:serena")).unwrap();
                if with_cast {
                    let id = p
                        .add_character("张三", Gender::Male, AgeGroup::Adult)
                        .unwrap();
                    let line = first_chapter(&p)
                        .into_iter()
                        .find(|s| s.kind == SegmentKind::Dialogue)
                        .unwrap();
                    p.set_segment_speaker(line.id, id).unwrap();
                }
            }
            let conn = Connection::open(path.join("project.sqlite")).unwrap();
            drop_columns(&conn, from);
            let before = snapshot(&conn);
            drop(conn);
            let p = Project::open(&path).unwrap();
            let conn = Connection::open(path.join("project.sqlite")).unwrap();
            let v: u32 = conn
                .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(v, SCHEMA_VERSION, "从 v{from} 升级");
            assert_eq!(snapshot(&conn), before, "从 v{from} 升级不丢数据");
            let want = if with_cast {
                NarrationMode::Multi
            } else {
                NarrationMode::Single
            };
            assert_eq!(
                p.narration_mode().unwrap(),
                want,
                "从 v{from}，有角色：{with_cast}"
            );
            assert_eq!(p.casting_consent_host().unwrap(), None);
        }
    }
}

/// 审核应用选角结果 = 用户要多人演播：模式切到多人。
#[test]
fn applying_casting_switches_to_multi() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    assert_eq!(p.narration_mode().unwrap(), NarrationMode::Single);
    let no_voices = |_: &[aw_project::VoiceCandidate]| Vec::new();
    p.apply_casting(&aw_project::ApplyPlan::default(), &no_voices)
        .unwrap();
    assert_eq!(p.narration_mode().unwrap(), NarrationMode::Multi);
}

/// 单人模式下合成好的台词用的是书的默认声音：应用选角切到多人时要全部置过时（审查 I-2），
/// 包括说话人没变的句子和锁定句。
#[test]
fn applying_casting_from_single_marks_ready_dialogue_stale() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    let segs = first_chapter(&p);
    for s in &segs {
        if s.kind != SegmentKind::Pause {
            ready(&p, s.id);
        }
    }
    let no_voices = |_: &[aw_project::VoiceCandidate]| Vec::new();
    p.apply_casting(&aw_project::ApplyPlan::default(), &no_voices)
        .unwrap();
    for s in first_chapter(&p) {
        match s.kind {
            SegmentKind::Dialogue => assert_eq!(s.status, SegmentStatus::Stale, "{}", s.text_raw),
            SegmentKind::Pause => {}
            _ => assert_eq!(s.status, SegmentStatus::Ready, "{}", s.text_raw),
        }
    }
    // 已经是多人时再应用一次：说话人和情绪都没变的句子不置过时
    for s in first_chapter(&p) {
        if s.kind != SegmentKind::Pause {
            ready(&p, s.id);
        }
    }
    p.apply_casting(&aw_project::ApplyPlan::default(), &no_voices)
        .unwrap();
    assert!(
        first_chapter(&p)
            .iter()
            .filter(|s| s.kind != SegmentKind::Pause)
            .all(|s| s.status == SegmentStatus::Ready)
    );
}

/// 角色表的置信度：该角色台词置信度的平均值；没有台词为 None（设计 §7）。
#[test]
fn characters_report_average_confidence() {
    let (_dir, path) = open_sample();
    let p = Project::open(&path).unwrap();
    let id = p
        .add_character("甲", Gender::Male, AgeGroup::Adult)
        .unwrap();
    let dialogue: Vec<i64> = first_chapter(&p)
        .iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert!(!dialogue.is_empty());
    let info = |p: &Project| {
        p.characters()
            .unwrap()
            .into_iter()
            .find(|c| c.id == id)
            .unwrap()
    };
    assert_eq!(info(&p).avg_confidence, None);
    p.set_speaker_for_segments(&dialogue, id).unwrap();
    let avg = info(&p).avg_confidence.expect("有台词时有置信度");
    assert!((0.0..=1.0).contains(&avg));
}
