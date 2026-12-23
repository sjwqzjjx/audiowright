// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 批量覆盖朗读稿：一步撤销、修订过期被拒、清空的句子不送合成。

mod common;

use std::sync::Arc;

use aw_project::{Project, SegmentInfo};
use common::{FakeEngine, Recorder};

fn content(s: &SegmentInfo) -> (i64, String, String, bool) {
    (
        s.id,
        s.text_raw.clone(),
        s.text_spoken.clone(),
        s.spoken_override,
    )
}

fn render(path: &std::path::Path, ch: i64) -> Vec<String> {
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    engine.texts()
}

#[test]
fn batch_is_one_undo_step_and_only_changed_lines_are_rendered_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    render(&path, ch);
    let p = Project::open(&path).unwrap();
    let before = p.segments(ch, 0, 100).unwrap();
    let ids: Vec<i64> = before.iter().rev().take(3).map(|s| s.id).collect();
    let same = before[before.len() - 3].text_spoken.clone();
    let revision = p.edit_revision().unwrap();
    let edits = [
        (ids[0], String::new()),
        (ids[1], "新的台词。".to_string()),
        (ids[2], same),
    ];
    assert_eq!(p.set_spoken_texts(revision, &edits).unwrap(), 2);
    assert_eq!(p.edit_revision().unwrap(), revision + 1, "整批只占一步");
    let after = p.segments(ch, 0, 100).unwrap();
    assert!(
        before
            .iter()
            .zip(&after)
            .all(|(a, b)| a.text_raw == b.text_raw)
    );
    let last = after.last().unwrap();
    assert!(last.text_spoken.is_empty() && last.spoken_override);
    assert!(!after[after.len() - 3].spoken_override, "没变的句子不动");

    assert_eq!(
        render(&path, ch),
        ["新的台词。"],
        "空句不送合成，也不挡整章完成"
    );
    assert!(common::all_ready(&path, ch));

    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    let undone = p.segments(ch, 0, 100).unwrap();
    assert!(before.iter().map(content).eq(undone.iter().map(content)));
    assert!(render(&path, ch).is_empty(), "撤销后沿用原来的成品");
    assert!(common::all_ready(&path, ch));
}

#[test]
fn stale_revision_or_unknown_line_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let ids: Vec<i64> = p
        .segments(ch, 0, 100)
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    let old = p.edit_revision().unwrap();
    p.set_spoken_text(ids[1], "别处改过。").unwrap();
    let before = p.segments(ch, 0, 100).unwrap();
    let edit = |id| (id, "改。".to_string());
    assert!(p.set_spoken_texts(old, &[edit(ids[2])]).is_err());
    let now = p.edit_revision().unwrap();
    assert!(p.set_spoken_texts(now, &[edit(ids[2]), edit(-1)]).is_err());
    assert_eq!(p.segments(ch, 0, 100).unwrap(), before);
    assert_eq!(p.edit_revision().unwrap(), now);
    assert_eq!(p.set_spoken_texts(now, &[]).unwrap(), 0);
    assert_eq!(p.edit_revision().unwrap(), now, "没有改动不占撤销步");
}
