// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 试听计划（设计 §11-2）：指定的句子高优先级合成、进正常缓存，不把整章排进队列。

mod common;

use std::sync::Arc;

use aw_project::{Project, SegmentStatus};
use aw_render::{RenderEvent, SynthError};
use common::{FakeEngine, Recorder};

#[test]
fn preview_retries_before_next_pick_without_queueing_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let segs = common::segments(&path, common::chapter_ids(&path)[0]);
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, n| (n == 1).then(|| SynthError::Failed("临时错误".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_preview(vec![segs[1].id, segs[2].id]);
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(
        engine.texts(),
        [&segs[1], &segs[1], &segs[2]].map(|s| s.text_spoken.clone())
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(p.segment(segs[1].id).unwrap().status, SegmentStatus::Ready);
    assert!(p.queue().unwrap().is_empty());
}

#[test]
fn preview_retry_stops_after_three_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let id = common::segments(&path, common::chapter_ids(&path)[0])[1].id;
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, _| Some(SynthError::Failed("持续失败".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_preview(vec![id]);
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(engine.calls(), 3);
    assert_eq!(
        rec.count(|e| matches!(
            e,
            RenderEvent::SegmentFailed {
                will_retry: false,
                ..
            }
        )),
        1
    );
    assert_eq!(
        Project::open(&path).unwrap().segment(id).unwrap().status,
        SegmentStatus::Failed
    );
}

#[test]
fn editing_paused_preview_gets_a_fresh_retry_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let id = common::segments(&path, common::chapter_ids(&path)[0])[1].id;
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, n| match n {
            1 | 3 | 4 => Some(SynthError::Failed("临时错误".into())),
            2 => Some(SynthError::Unavailable("暂停".into())),
            _ => None,
        }),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_preview(vec![id]);
    rec.wait("暂停后修改内容", |events| {
        events
            .iter()
            .any(|e| matches!(e, RenderEvent::EngineUnavailable { .. }))
    });
    let p = Project::open(&path).unwrap();
    p.set_spoken_text(id, "新内容。").unwrap();
    r.resume();
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(engine.calls(), 5);
    assert_eq!(p.segment(id).unwrap().status, SegmentStatus::Ready);
}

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
