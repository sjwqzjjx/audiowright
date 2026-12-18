// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 书的默认声音：读写、换声音时已就绪句标为过时。

mod common;

use aw_project::{Project, SegmentKind, SegmentStatus};
use rusqlite::Connection;

/// 把第一章所有非停顿句改成已就绪，返回改了几句。
fn mark_first_chapter_ready(path: &std::path::Path, p: &Project) -> u32 {
    let chapter = p.chapters().unwrap()[1].id;
    let conn = Connection::open(path.join("project.sqlite")).unwrap();
    let n = conn
        .execute(
            "UPDATE segment SET status = 'Ready', render_key = 'k' \
             WHERE chapter_id = ?1 AND kind != 'Pause'",
            [chapter],
        )
        .unwrap();
    u32::try_from(n).unwrap()
}

#[test]
fn set_default_voice_marks_ready_stale() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.default_voice_id().unwrap(), None);
    let ready = mark_first_chapter_ready(&path, &p);
    assert!(ready > 0);

    assert_eq!(p.set_default_voice_id(Some("qwen3:ryan")).unwrap(), ready);
    assert_eq!(p.default_voice_id().unwrap().as_deref(), Some("qwen3:ryan"));
    let chapter = p.chapters().unwrap()[1].id;
    for s in p.segments(chapter, 0, 1000).unwrap() {
        if s.kind != SegmentKind::Pause {
            assert_eq!(s.status, SegmentStatus::Stale, "第 {} 句", s.idx);
        }
    }
    // 同一个声音再设一次：不动句子
    assert_eq!(p.set_default_voice_id(Some("qwen3:ryan")).unwrap(), 0);
}

#[test]
fn set_default_voice_none_clears() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    p.set_default_voice_id(Some("qwen3:vivian")).unwrap();
    p.set_default_voice_id(None).unwrap();
    assert_eq!(p.default_voice_id().unwrap(), None);
    let reopened = Project::open(&path).unwrap();
    assert_eq!(reopened.default_voice_id().unwrap(), None);
}
