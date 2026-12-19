// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 表结构 v5：情绪、说话人锁定、角色扩展列、选角任务与草稿表。

mod common;

use aw_project::{AgeGroup, CastingState, Emotion, Gender, Project, SegmentKind};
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

/// 把新建的项目退回 v4 的样子（删掉 v5 的列和表），再打开看迁移。
fn downgrade_to_v4(path: &std::path::Path) {
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute_batch(
        "DROP TABLE casting_draft; DROP TABLE casting_draft_character; DROP TABLE casting_job;
         ALTER TABLE segment DROP COLUMN emotion; ALTER TABLE segment DROP COLUMN intensity;
         ALTER TABLE segment DROP COLUMN speaker_locked;
         ALTER TABLE character DROP COLUMN aliases_json; ALTER TABLE character DROP COLUMN gender;
         ALTER TABLE character DROP COLUMN age; ALTER TABLE character DROP COLUMN description;
         ALTER TABLE character DROP COLUMN is_narrator;
         ALTER TABLE segment DROP COLUMN voice_override;
         ALTER TABLE book DROP COLUMN cloud_spent_micro; ALTER TABLE book DROP COLUMN cloud_limit_micro;
         UPDATE schema_version SET version = 4;",
    )
    .unwrap();
}

#[test]
fn migrate_v4_to_v5() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    downgrade_to_v4(&path);
    drop(Project::open(&path).unwrap());
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    let v: u32 = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, aw_project::SCHEMA_VERSION);
    let seg = columns(&conn, "segment");
    for c in ["emotion", "intensity", "speaker_locked"] {
        assert!(seg.contains(&c.to_string()), "segment 缺 {c}");
    }
    let ch = columns(&conn, "character");
    for c in [
        "aliases_json",
        "gender",
        "age",
        "description",
        "is_narrator",
        "voice_id",
    ] {
        assert!(ch.contains(&c.to_string()), "character 缺 {c}");
    }
    for t in ["casting_job", "casting_draft", "casting_draft_character"] {
        assert!(!columns(&conn, t).is_empty(), "缺表 {t}");
    }
    let narrators: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM character WHERE is_narrator = 1 AND name = '旁白'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(narrators, 1);
}

#[test]
fn fresh_project_marks_narrator() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    let n: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM character WHERE is_narrator = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn emotion_roundtrip() {
    for &e in Emotion::ALL {
        assert_eq!(Emotion::parse(e.as_str()).unwrap(), e);
        assert!(!e.label_zh().is_empty());
    }
    assert_eq!(Emotion::ALL.len(), 10);
    assert_eq!(Emotion::Fearful.as_str(), "fearful");
    assert!(Emotion::parse("joy").is_err());
    assert_eq!(Gender::parse("female").unwrap(), Gender::Female);
    assert_eq!(AgeGroup::parse("elder").unwrap(), AgeGroup::Elder);
    assert_eq!(
        CastingState::parse("PendingReview").unwrap(),
        CastingState::PendingReview
    );
}

#[test]
fn segment_info_has_casting_fields() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap();
    let body = ch.iter().find(|c| c.title.contains("开始")).unwrap();
    let segs = p.segments(body.id, 0, 100).unwrap();
    let d = segs
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    assert!(d.character_id.is_some());
    assert_eq!(d.emotion, None);
    assert_eq!(d.intensity, None);
    assert!((d.confidence - 1.0).abs() < f32::EPSILON);
    assert!(!d.speaker_locked);
}
