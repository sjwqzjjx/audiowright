// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染器启动时就带上暂停状态（手动暂停、云端暂停），第一次取句之前生效；
//! 自动继续可以只恢复本机、云端保持暂停；内部重启时等在飞的云端请求自然完成，不放弃。

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use aw_project::{Project, SegmentStatus};
use aw_render::{
    CloudOptions, RenderEvent, Renderer, RendererConfig, Synth, SynthAudio, SynthError,
    SynthRequest, billable_chars, cloud_cost_micro,
};
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";
const PRICE: u64 = 10_000;

/// 一章三句，第二句用云端声音；章已在持久队列里（上次渲染排过队）。
fn setup() -> (tempfile::TempDir, std::path::PathBuf, i64, i64, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let seg = common::segments(&path, ch)[1].clone();
    let p = Project::open(&path).unwrap();
    p.set_segment_voice_override(seg.id, Some(VOLC)).unwrap();
    p.enqueue_chapters(&[ch], 0).unwrap();
    (dir, path, ch, seg.id, seg.text_spoken)
}

/// 发 HTTP 前先过取消门（同真实云端客户端），然后交给假引擎（可卡住）。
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

fn start(
    path: &std::path::Path,
    local: &Arc<FakeEngine>,
    cloud: &Arc<FakeEngine>,
    rec: &Arc<Recorder>,
    config: RendererConfig,
) -> Renderer {
    let opts = CloudOptions {
        engine: Some(Arc::new(Gated(cloud.clone())) as Arc<dyn Synth>),
        concurrency: 2,
        local_only: false,
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    Renderer::start_with_cloud(path, local.clone(), opts, rec.clone(), config).unwrap()
}

fn ready_count(rec: &Recorder) -> usize {
    rec.count(|e| matches!(e, RenderEvent::SegmentReady { .. }))
}

fn wait_in_flight(engine: &FakeEngine) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.in_flight.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "请求没有发出");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn start_paused_dispatches_nothing_until_resume() {
    let (_d, path, ch, _id, _text) = setup();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let config = RendererConfig {
        start_paused: true,
        ..common::config(2)
    };
    let r = start(&path, &local, &cloud, &rec, config);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(cloud.calls(), 0, "带暂停启动时不应派发云端请求");
    assert_eq!(local.calls(), 0, "带暂停启动时不应拉起本机合成");
    assert_eq!(ready_count(&rec), 0);
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1);
}

#[test]
fn start_cloud_paused_renders_local_only() {
    let (_d, path, ch, cloud_id, _text) = setup();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let config = RendererConfig {
        cloud_paused: true,
        ..common::config(2)
    };
    let r = start(&path, &local, &cloud, &rec, config);
    rec.wait("本机句完成", |es| {
        es.iter()
            .filter(|e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if *segment_id != cloud_id))
            .count()
            >= 2
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(cloud.calls(), 0, "带云端暂停启动时不应派发云端请求");
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::CloudPaused { .. })),
        0,
        "调用方已知道云端暂停，不再发事件"
    );
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1);
}

#[test]
fn resume_local_keeps_cloud_paused() {
    let (_d, path, ch, _id, _text) = setup();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let config = RendererConfig {
        start_paused: true,
        cloud_paused: true,
        ..common::config(2)
    };
    let r = start(&path, &local, &cloud, &rec, config);
    r.resume_local();
    rec.wait("本机句完成", |es| {
        es.iter()
            .filter(|e| matches!(e, RenderEvent::SegmentReady { .. }))
            .count()
            >= 2
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(cloud.calls(), 0, "只恢复本机时云端仍暂停");
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1);
}

/// 内部重启：等已发出的云端请求做完再停，结果照常写缓存、记一笔成功的花费，不放弃。
#[test]
fn settling_shutdown_waits_for_sent_cloud_request() {
    let (_d, path, _ch, id, text) = setup();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&text);
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec, common::config(2));
    wait_in_flight(&cloud);
    let releaser = {
        let cloud = cloud.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            cloud.release();
        })
    };
    let abandoned = futures::executor::block_on(r.shutdown_settling_cloud(Duration::from_secs(10)));
    releaser.join().unwrap();
    assert_eq!(abandoned, 0);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.segment(id).unwrap().status, SegmentStatus::Ready);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    let cost = cloud_cost_micro(billable_chars(&text), PRICE);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, cost);
    assert_eq!(cloud.calls(), 1);
}

/// 等不到（超时）才放弃，返回放弃的云端请求数，界面据此提示“已按已发出计入”。
#[test]
fn settling_shutdown_abandons_after_timeout() {
    let (_d, path, _ch, id, text) = setup();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&text);
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec, common::config(2));
    wait_in_flight(&cloud);
    let began = Instant::now();
    let abandoned =
        futures::executor::block_on(r.shutdown_settling_cloud(Duration::from_millis(150)));
    assert!(began.elapsed() < Duration::from_secs(3));
    assert_eq!(abandoned, 1);
    let p = Project::open(&path).unwrap();
    assert_ne!(p.segment(id).unwrap().status, SegmentStatus::Ready);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    let cost = cloud_cost_micro(billable_chars(&text), PRICE);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, cost, "按已发出计入");
    cloud.release();
}

/// 没有云端请求在飞时不等：本机在飞的直接取消（不花钱）。
#[test]
fn settling_shutdown_does_not_wait_for_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let seg = common::segments(&path, ch)[1].clone();
    let local = Arc::new(FakeEngine::new(1));
    local.hold(&seg.text_spoken);
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec, common::config(1));
    r.enqueue_chapter(ch).unwrap();
    wait_in_flight(&local);
    let began = Instant::now();
    let abandoned = futures::executor::block_on(r.shutdown_settling_cloud(Duration::from_secs(10)));
    assert_eq!(abandoned, 0);
    assert!(began.elapsed() < Duration::from_secs(2), "不应等本机合成");
    local.release();
}
