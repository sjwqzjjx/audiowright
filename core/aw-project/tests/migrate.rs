// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 表结构 v2：新建即 v2、v1 打开时迁移、遗留 Rendering 复位、并发写等待而不是报锁。

mod common;

use std::time::Duration;

use aw_project::{Project, SCHEMA_VERSION, SegmentStatus};
use rusqlite::Connection;

/// 前一段（M1-②）发布的 v1 建表语句，最小数据：1 本书、1 章、2 句。
const V1_DB: &str = "
CREATE TABLE schema_version (version INTEGER NOT NULL);
INSERT INTO schema_version VALUES (1);
CREATE TABLE book (id INTEGER PRIMARY KEY, title TEXT NOT NULL, author TEXT, language TEXT NOT NULL,
  structure TEXT NOT NULL, cover_path TEXT, source_path TEXT NOT NULL, normalizer_version INTEGER NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, settings_json TEXT NOT NULL DEFAULT '{}');
CREATE TABLE volume (id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL REFERENCES book(id), idx INTEGER NOT NULL,
  title TEXT NOT NULL, cover_path TEXT);
CREATE TABLE chapter (id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL REFERENCES book(id),
  volume_id INTEGER REFERENCES volume(id), idx INTEGER NOT NULL, title TEXT NOT NULL, kind TEXT NOT NULL,
  narrate INTEGER NOT NULL, source_ref TEXT, char_count INTEGER NOT NULL, est_duration_ms INTEGER NOT NULL,
  status TEXT NOT NULL);
CREATE TABLE character (id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL REFERENCES book(id), name TEXT NOT NULL,
  voice_id TEXT, line_count INTEGER NOT NULL DEFAULT 0);
CREATE TABLE segment (id INTEGER PRIMARY KEY, chapter_id INTEGER NOT NULL REFERENCES chapter(id),
  idx INTEGER NOT NULL, para_idx INTEGER NOT NULL, kind TEXT NOT NULL, text_raw TEXT NOT NULL,
  text_spoken TEXT NOT NULL, spoken_override INTEGER NOT NULL DEFAULT 0, lang TEXT NOT NULL,
  character_id INTEGER REFERENCES character(id), pause_ms INTEGER, render_key TEXT, status TEXT NOT NULL,
  confidence REAL NOT NULL DEFAULT 1.0, normalizer_version INTEGER NOT NULL);
CREATE TABLE lexicon (id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL REFERENCES book(id), term TEXT NOT NULL,
  reading TEXT NOT NULL, UNIQUE (book_id, term));
INSERT INTO book VALUES (1, '旧书', NULL, 'zh', 'Flat', NULL, 'source/a.txt', 999, 0, 0, '{}');
INSERT INTO chapter VALUES (1, 1, NULL, 0, '第一章', 'Body', 1, NULL, 4, 1000, 'Pending');
INSERT INTO segment VALUES (1, 1, 0, 0, 'Heading', '第一章', '第一章', 0, 'zh', NULL, NULL, NULL, 'Pending', 1.0, 999);
INSERT INTO segment VALUES (2, 1, 1, 1, 'Narration', '正文。', '正文。', 0, 'zh', NULL, NULL, NULL, 'Rendering', 1.0, 999);
";

fn version(path: &std::path::Path) -> u32 {
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_project_is_current_with_seed() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    assert_eq!(SCHEMA_VERSION, 17);
    assert_eq!(version(&path), SCHEMA_VERSION);
    let p = Project::open(&path).unwrap();
    assert_ne!(p.book_seed().unwrap(), 0);
    assert_eq!(p.default_voice_id().unwrap(), None);
}

#[test]
fn v1_project_migrates_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("旧.awproj");
    std::fs::create_dir(&path).unwrap();
    Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute_batch(V1_DB)
        .unwrap();
    let p = Project::open(&path).unwrap();
    assert_eq!(version(&path), SCHEMA_VERSION);
    // v4：旧句子的 rev 从 0 开始
    let rev: i64 = Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row("SELECT rev FROM segment WHERE id = 2", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rev, 0);
    // 迁移前就存在的项目当作已经建完
    let complete: i64 = Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row("SELECT import_complete FROM book", [], |r| r.get(0))
        .unwrap();
    assert_eq!(complete, 1);
    let seed = p.book_seed().unwrap();
    assert_ne!(seed, 0);
    let segs = p.segments(1, 0, 10).unwrap();
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[1].text_raw, "正文。");
    // 打开项目不复位遗留的 Rendering（由拿到渲染锁的渲染器复位）
    assert_eq!(segs[1].status, SegmentStatus::Rendering);
    drop(p);
    // 再次打开不重复迁移、种子不变
    let p = Project::open(&path).unwrap();
    assert_eq!(p.book_seed().unwrap(), seed);
}

#[test]
fn reset_rendering_returns_to_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute("UPDATE segment SET status = 'Rendering'", [])
        .unwrap();
    drop(conn);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[1].id;
    assert!(p.reset_rendering().unwrap() > 0);
    assert!(
        p.segments(ch, 0, 100)
            .unwrap()
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
}

#[test]
fn concurrent_writer_waits_not_locked() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[1].id;
    let seg = p.segments(ch, 1, 1).unwrap()[0].id;
    let db = path.join("project.sqlite");
    let holder = std::thread::spawn(move || {
        let conn = Connection::open(db).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE; UPDATE book SET updated_at = 1;")
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        conn.execute_batch("COMMIT;").unwrap();
    });
    std::thread::sleep(Duration::from_millis(50));
    p.set_spoken_text(seg, "改过的朗读文本").unwrap();
    holder.join().unwrap();
}

#[test]
fn v13_keeps_old_audio_and_can_upgrade_only_known_fallbacks() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let db = Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch("DROP TABLE render_manifest;
        UPDATE schema_version SET version = 13;
        UPDATE segment SET status='Ready', render_key='legacy', model_profile='volc', model_id='volc-tts';
        UPDATE segment SET model_profile='qwen3-tts-1.7b-customvoice-8bit',
            model_id='qwen3-tts-0.6b-customvoice-8bit' WHERE id=(SELECT min(id) FROM segment);").unwrap();
    let id = db
        .query_row("SELECT min(id) FROM segment", [], |r| r.get(0))
        .unwrap();
    let p = Project::open(&path).unwrap();
    assert_eq!(version(&path), SCHEMA_VERSION);
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Ready);
    assert!(p.render_manifest(id).unwrap().is_none());
    let high = "qwen3-tts-1.7b-customvoice-8bit";
    assert_eq!(p.degraded_count(high).unwrap(), 1);
    assert_eq!(p.mark_degraded_stale(high).unwrap(), 1);
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Stale);
    assert_eq!(p.degraded_count(high).unwrap(), 0);
}
