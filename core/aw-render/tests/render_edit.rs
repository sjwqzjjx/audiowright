// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染中编辑：改的是正在合成的那一句（假引擎卡住它），结果回来时不能覆盖新内容，
//! 句子被删时不能让循环暂停。

mod common;

use std::path::Path;
use std::sync::Arc;

use aw_project::{Project, SegmentStatus};
use aw_render::{EngineKind, KeyParts, RenderEvent, VOICE_VERSION, render_key, segment_seed};
use common::{FakeEngine, Recorder};

/// 按句子当前的朗读文本算出应有的缓存键（nonce 为 0、旁白默认声音）。
fn expected_key(path: &Path, id: i64) -> String {
    let p = Project::open(path).unwrap();
    let spoken = p.segment(id).unwrap().text_spoken;
    let seed = segment_seed(p.book_seed().unwrap(), &spoken, 0);
    render_key(&KeyParts {
        text_spoken: &spoken,
        voice_id: common::VOICE,
        voice_version: VOICE_VERSION,
        language: "zh",
        seed,
        model_profile: common::PROFILE,
        style: None,
        engine: EngineKind::Local,
    })
}

fn stored_key(path: &Path, id: i64) -> Option<String> {
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row("SELECT render_key FROM segment WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

fn paused(rec: &Recorder) -> usize {
    rec.count(|e| matches!(e, RenderEvent::EngineUnavailable { .. }))
}

/// 卡住第 `n` 句，开始渲染整章，等它开始合成后返回。
fn start_holding(
    path: &Path,
    n: usize,
) -> (
    aw_render::Renderer,
    Arc<FakeEngine>,
    Arc<Recorder>,
    i64,
    i64,
) {
    let ch = common::chapter_ids(path)[0];
    let seg = common::segments(path, ch)[n].clone();
    let engine = Arc::new(FakeEngine::new(5));
    engine.hold(&seg.text_spoken);
    let rec = Arc::new(Recorder::default());
    let r = common::start(path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("卡住的句子开始合成", |e| {
        e.contains(&RenderEvent::SegmentStarted {
            segment_id: seg.id,
            chapter_id: ch,
        })
    });
    (r, engine, rec, ch, seg.id)
}

#[test]
fn spoken_text_edit_of_in_flight_segment_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let (r, engine, rec, ch, id) = start_holding(&path, 1);
    Project::open(&path)
        .unwrap()
        .set_spoken_text(id, "改过的朗读。")
        .unwrap();
    engine.release();
    rec.wait("改过的句子重新合成", |_| {
        engine.texts().iter().any(|t| t == "改过的朗读。")
    });
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0);
    assert!(common::all_ready(&path, ch));
    assert_eq!(stored_key(&path, id), Some(expected_key(&path, id)));
}

#[test]
fn text_edit_of_in_flight_segment_does_not_pause() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let (r, engine, rec, ch, id) = start_holding(&path, 1);
    let new = Project::open(&path)
        .unwrap()
        .update_segment_text(id, "删掉重建的句子。")
        .unwrap();
    engine.release();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0, "{:?}", rec.events());
    assert!(common::all_ready(&path, ch));
    assert!(engine.texts().contains(&new[0].text_spoken));
    // 旧句已经不存在，它的结果被丢弃，不发 SegmentReady
    assert_eq!(
        rec.count(
            |e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if *segment_id == id)
        ),
        0
    );
}

#[test]
fn lexicon_edit_of_in_flight_segment_rerenders() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let (r, engine, rec, ch, id) = start_holding(&path, 1);
    let changed = Project::open(&path)
        .unwrap()
        .lexicon_add("句", "剧")
        .unwrap();
    assert!(changed >= 1);
    let spoken = Project::open(&path)
        .unwrap()
        .segment(id)
        .unwrap()
        .text_spoken;
    assert!(spoken.contains('剧'), "{spoken}");
    engine.release();
    rec.wait("按词典重新合成", |_| {
        engine.texts().contains(&spoken)
    });
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0);
    assert_eq!(
        Project::open(&path).unwrap().segment(id).unwrap().status,
        SegmentStatus::Ready
    );
    assert_eq!(stored_key(&path, id), Some(expected_key(&path, id)));
}

#[test]
fn hinted_segment_deleted_remaps_and_keeps_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 5);
    let ch = common::chapter_ids(&path)[0];
    let segs = common::segments(&path, ch);
    let hinted = segs[2].clone();
    let engine = Arc::new(FakeEngine::new(5));
    engine.hold(&hinted.text_spoken);
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.hint_playback(hinted.id);
    rec.wait("提示句开始合成", |e| {
        e.iter().any(|x| matches!(x, RenderEvent::SegmentStarted { segment_id, .. } if *segment_id == hinted.id))
    });
    let new = Project::open(&path)
        .unwrap()
        .update_segment_text(hinted.id, "播放位置这句改了。")
        .unwrap();
    engine.release();
    // 提示映射到同章同位置的新句，从它起往后 lookahead 句照常合成
    rec.wait("新句就绪", |e| {
        e.iter().any(|x| matches!(x, RenderEvent::SegmentReady { segment_id, .. } if *segment_id == new[0].id))
    });
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0, "{:?}", rec.events());
    let after = common::segments(&path, ch);
    assert!(after[2..].iter().all(|s| s.status == SegmentStatus::Ready));
}

#[test]
fn regenerate_target_deleted_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let (r, engine, rec, ch, _) = start_holding(&path, 1);
    // 不选最后一句：SQLite 会把删掉的最大 id 复用给新句
    let target = common::segments(&path, ch)[2].id;
    r.regenerate(target).unwrap();
    Project::open(&path)
        .unwrap()
        .update_segment_text(target, "换一版之前就删了。")
        .unwrap();
    engine.release();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0, "{:?}", rec.events());
    assert!(common::all_ready(&path, ch));
}

#[test]
fn last_segment_edited_in_flight_with_reused_id_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let last = common::segments(&path, ch).len() - 1;
    let (r, engine, rec, ch, id) = start_holding(&path, last);
    let new = Project::open(&path)
        .unwrap()
        .update_segment_text(id, "最后一句改了。")
        .unwrap();
    // 删掉的是最大 id，新句拿到同一个 id
    assert_eq!(new[0].id, id);
    engine.release();
    rec.wait("新句合成", |_| {
        engine.texts().contains(&new[0].text_spoken)
    });
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(paused(&rec), 0);
    assert_eq!(stored_key(&path, id), Some(expected_key(&path, id)));
}
