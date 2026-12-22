// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 同键合成只占一个通道，逐句校验版本、处理取消和重试。

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aw_project::{Project, SegmentStatus};
use aw_render::{CloudOptions, RenderEvent, Renderer, SynthError, billable_chars};
use common::{FakeEngine, Recorder};

const TEXT: &str = "知道了。";

/// 每章取一句，同文但版本不同。
fn repeated(dir: &Path, count: usize) -> (PathBuf, Vec<i64>) {
    let path = common::make_project(dir, count, 2);
    let p = Project::open(&path).unwrap();
    let ids = common::chapter_ids(&path)
        .into_iter()
        .enumerate()
        .map(|(i, ch)| {
            let id = p.segments(ch, 0, 10).unwrap()[1].id;
            for _ in 0..=i {
                p.set_spoken_text(id, TEXT).unwrap();
            }
            id
        })
        .collect();
    (path, ids)
}

fn start_cloud(path: &Path, ids: &[i64], cloud: &Arc<FakeEngine>, rec: &Arc<Recorder>) -> Renderer {
    let p = Project::open(path).unwrap();
    for &id in ids {
        p.set_segment_voice_override(id, Some("volc:BV001_streaming"))
            .unwrap();
    }
    // 只够一次合成，重复预留会误触发上限。
    p.set_cloud_spend_limit(Some(billable_chars(TEXT))).unwrap();
    let opts = CloudOptions {
        engine: Some(cloud.clone()),
        concurrency: 4,
        local_only: false,
        price_micro_per_10k_chars: 10_000,
        ..Default::default()
    };
    Renderer::start_with_cloud(
        path,
        Arc::new(FakeEngine::new(1)),
        opts,
        rec.clone(),
        common::config(2),
    )
    .unwrap()
}

fn wait_started(rec: &Recorder, n: usize) {
    rec.wait("所有同键句开始合成", |events| {
        events
            .iter()
            .filter(|e| matches!(e, RenderEvent::SegmentStarted { .. }))
            .count()
            == n
            || events
                .iter()
                .any(|e| matches!(e, RenderEvent::CloudSpendLimitReached { .. }))
    });
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::CloudSpendLimitReached { .. })),
        0
    );
}

#[test]
fn four_cloud_segments_share_one_reservation_and_one_charge() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 4);
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start_cloud(&path, &ids, &cloud, &rec);
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 4);
    rec.wait_idle_after(1);
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(cloud.calls(), 1);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, billable_chars(TEXT));
    let file = p.segment_audio_path(ids[0]).unwrap().unwrap();
    for id in ids {
        assert_eq!(p.segment(id).unwrap().status, SegmentStatus::Ready);
        assert_eq!(p.segment_audio_path(id).unwrap().unwrap(), file);
    }
}

#[test]
fn shared_chapter_finishes_and_leaves_a_lane_for_other_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let p = Project::open(&path).unwrap();
    let ch = common::chapter_ids(&path)[0];
    let segments = common::segments(&path, ch);
    for s in &segments[1..4] {
        p.set_spoken_text(s.id, TEXT).unwrap();
    }
    let engine = Arc::new(FakeEngine::new(1));
    engine.hold(TEXT);
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("同键句只占一个通道，末句先完成", |events| {
        events.iter().any(|e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if *segment_id == segments[4].id))
    });
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::ChapterReady { .. })),
        0
    );
    engine.release();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 3, "标题、重复句、末句各一次");
    assert!(common::all_ready(&path, ch));
}

#[test]
fn editing_one_subscriber_does_not_invalidate_others() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 3);
    let p = Project::open(&path).unwrap();
    let engine = Arc::new(FakeEngine::new(1));
    engine.hold(TEXT);
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 3);
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 3);
    p.set_spoken_text(ids[1], "改过了。").unwrap();
    engine.release();
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(engine.calls(), 1);
    assert_eq!(p.segment(ids[1]).unwrap().status, SegmentStatus::Stale);
    assert_eq!(p.segment(ids[0]).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.segment(ids[2]).unwrap().status, SegmentStatus::Ready);
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::SegmentReady { .. })),
        2
    );
}

#[test]
fn cancelling_first_chapter_keeps_shared_cloud_request() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 2);
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(TEXT);
    let rec = Arc::new(Recorder::default());
    let r = start_cloud(&path, &ids, &cloud, &rec);
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 2);
    r.cancel_chapter(common::chapter_ids(&path)[0]);
    r.gc_cache().unwrap();
    cloud.release();
    rec.wait_idle_after(1);
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(cloud.calls(), 1);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, billable_chars(TEXT));
    assert_eq!(p.segment(ids[0]).unwrap().status, SegmentStatus::Pending);
    assert_eq!(p.segment(ids[1]).unwrap().status, SegmentStatus::Ready);
}

#[test]
fn cancelling_all_releases_reservation_and_allows_same_key_again() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 2);
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(TEXT);
    let rec = Arc::new(Recorder::default());
    let r = start_cloud(&path, &ids, &cloud, &rec);
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 2);
    r.cancel_all();
    r.gc_cache().unwrap();
    let p = Project::open(&path).unwrap();
    for &id in &ids {
        assert_eq!(p.segment(id).unwrap().status, SegmentStatus::Pending);
    }
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 0);
    rec.clear();
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 2);
    cloud.release();
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, billable_chars(TEXT));
    assert_eq!(p.segment(ids[1]).unwrap().status, SegmentStatus::Ready);
}

#[test]
fn shared_preview_retries_once_for_both_subscribers() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 2);
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, n| (n == 1).then(|| SynthError::Failed("临时错误".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_preview(ids);
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(engine.calls(), 2);
    assert_eq!(
        rec.count(|e| matches!(
            e,
            RenderEvent::SegmentFailed {
                will_retry: true,
                ..
            }
        )),
        2
    );
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::SegmentReady { .. })),
        2
    );
}

#[test]
fn paused_preview_resumes_only_uncancelled_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 2);
    let cloud = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, n| (n == 1).then(|| SynthError::Unavailable("服务不可用".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = start_cloud(&path, &ids, &cloud, &rec);
    r.enqueue_preview(ids.clone());
    rec.wait("云端暂停", |events| {
        events
            .iter()
            .any(|e| matches!(e, RenderEvent::CloudPaused { .. }))
    });
    assert_eq!(cloud.calls(), 1);
    r.cancel_chapter(common::chapter_ids(&path)[1]);
    let before = rec.events().len();
    r.resume();
    rec.wait_idle_after(before);
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(cloud.calls(), 2);
    assert_eq!(p.segment(ids[0]).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.segment(ids[1]).unwrap().status, SegmentStatus::Pending);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, billable_chars(TEXT));
}

#[test]
fn regenerate_detaches_one_subscriber_and_uses_new_seed() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ids) = repeated(dir.path(), 2);
    let engine = Arc::new(FakeEngine::new(1));
    engine.hold(TEXT);
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_preview(ids.clone());
    wait_started(&rec, 2);
    r.regenerate(ids[0]).unwrap();
    wait_started(&rec, 3);
    engine.release();
    rec.wait_idle_after(1);
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(engine.calls(), 2);
    let audio = |id| p.segment_audio_path(id).unwrap().unwrap();
    assert_ne!(audio(ids[0]), audio(ids[1]));
}
