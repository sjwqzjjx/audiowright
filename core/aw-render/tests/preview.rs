// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 试听计划（设计 §11-2）：指定的句子高优先级合成、进正常缓存，不把整章排进队列。

mod common;

use std::sync::Arc;

use aw_project::{Project, SegmentStatus};
use common::{FakeEngine, Recorder};

#[test]
fn preview_segments_render_without_queueing_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 3, 6);
    let ids = common::chapter_ids(&path);
    let segs = common::segments(&path, ids[2]);
    let picks = vec![segs[1].id, segs[4].id];
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_preview(picks.clone());
    rec.wait("试听句就绪", |e| {
        picks.iter().all(|id| {
            e.iter().any(|e| {
                matches!(e, aw_render::RenderEvent::SegmentReady { segment_id, .. } if segment_id == id)
            })
        })
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    let ready: Vec<i64> = p
        .segments(ids[2], 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.status == SegmentStatus::Ready)
        .map(|s| s.id)
        .collect();
    assert_eq!(ready, picks, "只合成试听句");
    assert!(p.queue().unwrap().is_empty(), "不排队");
    // 结果进了正常缓存：句子有音频键
    assert!(p.segment_audio_path(picks[0]).unwrap().is_some());
}
