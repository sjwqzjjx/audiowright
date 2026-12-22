// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 用户主动取消已经发出的云端请求：直接放弃，不留待核账记录、不拦截同一句；
//! 费用按已发出计入花费（保守，避免超出上限）。

mod common;

use std::sync::Arc;
use std::time::Duration;

use aw_project::Project;
use aw_render::{
    CloudOptions, RenderEvent, Renderer, Synth, SynthAudio, SynthError, SynthRequest,
    billable_chars, cloud_cost_micro,
};
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";
const PRICE: u64 = 10_000;

/// 发 HTTP 前先过取消门，然后交给假引擎（可卡住）。
struct Gated(Arc<FakeEngine>);

#[async_trait::async_trait]
impl Synth for Gated {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        self.0.synthesize(req).await
    }
    async fn synthesize_cloud(
        &self,
        req: SynthRequest,
        _charge_id: String,
        before_send: Box<dyn FnOnce() -> bool + Send>,
    ) -> Result<SynthAudio, SynthError> {
        if !before_send() {
            return Err(SynthError::Cancelled);
        }
        self.0.synthesize(req).await
    }
}

fn start(path: &std::path::Path, cloud: &Arc<FakeEngine>, rec: &Arc<Recorder>) -> Renderer {
    let opts = CloudOptions {
        engine: Some(Arc::new(Gated(cloud.clone())) as Arc<dyn Synth>),
        concurrency: 2,
        local_only: false,
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    let local = Arc::new(FakeEngine::new(1));
    Renderer::start_with_cloud(path, local, opts, rec.clone(), common::config(2)).unwrap()
}

fn wait_in_flight(cloud: &FakeEngine) {
    for _ in 0..400 {
        if cloud.in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("云端请求没有发出");
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf, i64, i64, String, u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let seg = common::segments(&path, ch)[1].clone();
    Project::open(&path)
        .unwrap()
        .set_segment_voice_override(seg.id, Some(VOLC))
        .unwrap();
    let cost = cloud_cost_micro(billable_chars(&seg.text_spoken), PRICE);
    (dir, path, ch, seg.id, seg.text_spoken, cost)
}

fn assert_abandoned(path: &std::path::Path, cost: u64) {
    let p = Project::open(path).unwrap();
    assert!(
        p.pending_cloud_charges().unwrap().is_empty(),
        "用户取消不应留下待核账记录"
    );
    assert_eq!(
        p.cloud_spend().unwrap().spent_micro,
        cost,
        "按已发出计入花费"
    );
}

#[test]
fn cancelling_sent_cloud_request_needs_no_reconciliation() {
    let (_d, path, ch, id, text, cost) = setup();
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&text);
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    wait_in_flight(&cloud);
    r.cancel_chapter(ch);
    let metrics = r.cloud_metrics().unwrap();
    assert_eq!(metrics.unknown_requests, 0);
    assert_eq!(metrics.reserved_micro, 0);
    assert_abandoned(&path, cost);
    // 同一句可以立刻重新合成，不被拦截
    cloud.release();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("重新合成", |es| {
        es.iter()
            .any(|e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if *segment_id == id))
    });
    common::shutdown(r);
    assert_eq!(cloud.calls(), 2);
}

#[test]
fn stopping_with_sent_cloud_request_needs_no_reconciliation() {
    let (_d, path, ch, _id, text, cost) = setup();
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&text);
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    wait_in_flight(&cloud);
    common::shutdown(r);
    assert_abandoned(&path, cost);
    // 重启后不被拦截
    cloud.release();
    let r = start(&path, &cloud, &rec);
    rec.clear();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
}

#[test]
fn timeout_after_send_still_requires_reconciliation() {
    let (_d, path, ch, id, _text, _cost) = setup();
    let cloud = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, _| Some(SynthError::BillingUnknown("请求超时".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("结果不明", |es| {
        es.iter().any(
            |e| matches!(e, RenderEvent::SegmentFailed { segment_id, .. } if *segment_id == id),
        )
    });
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.pending_cloud_charges().unwrap().len(), 1);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 0);
}

/// 只暂停云端：云端句不派发、本机句照常完成，不发 CloudPaused；resume 后恢复派发。
#[test]
fn pause_cloud_keeps_local_rendering_until_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let segs = common::segments(&path, ch);
    let cloud_id = segs[1].id;
    Project::open(&path)
        .unwrap()
        .set_segment_voice_override(cloud_id, Some(VOLC))
        .unwrap();
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &cloud, &rec);
    r.pause_cloud();
    r.enqueue_chapter(ch).unwrap();
    let others: Vec<i64> = segs
        .iter()
        .map(|s| s.id)
        .filter(|&i| i != cloud_id)
        .collect();
    rec.wait("本机句完成", |es| {
        others.iter().all(|id| {
            es.iter().any(
                |e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if segment_id == id),
            )
        })
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(cloud.calls(), 0, "云端暂停时不应派发云端句");
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::CloudPaused { .. })),
        0
    );
    r.pause_cloud();
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1);
}
