// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端限流与按引擎区分的不可用（评审 §5）：限流只退避 / 暂停云端，本机句子照常完成；
//! 限流有全局预算（被限流的请求数、累计退避时长），超出后云端暂停并给中文提示；
//! 尊重服务端建议的等待时间；本机合成超时不在渲染器里再重试。

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aw_project::{Project, SegmentStatus};
use aw_render::{
    CloudOptions, CloudPauseReason, RateLimitPolicy, RenderEvent, Renderer, Synth, SynthError,
};
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";

fn fast_policy(max_limited_requests: u32) -> RateLimitPolicy {
    RateLimitPolicy {
        backoff_base: Duration::from_millis(5),
        backoff_max: Duration::from_millis(40),
        max_limited_requests,
        max_backoffs: max_limited_requests,
        max_total_backoff: Duration::from_secs(10),
    }
}

fn start(
    path: &std::path::Path,
    local: &Arc<FakeEngine>,
    cloud: &Arc<FakeEngine>,
    policy: RateLimitPolicy,
    rec: &Arc<Recorder>,
) -> Renderer {
    let opts = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        concurrency: 4,
        rate_limit: policy,
        ..Default::default()
    };
    Renderer::start_with_cloud(path, local.clone(), opts, rec.clone(), common::config(2)).unwrap()
}

/// 第奇数句改成火山声音，返回 (本机句 id, 云端句 id)。
fn split_voices(path: &std::path::Path, ch: i64) -> (Vec<i64>, Vec<i64>) {
    let p = Project::open(path).unwrap();
    let (mut local, mut cloud) = (Vec::new(), Vec::new());
    for (i, s) in p.segments(ch, 0, 1000).unwrap().iter().enumerate() {
        if i % 2 == 1 {
            p.set_segment_voice_override(s.id, Some(VOLC)).unwrap();
            cloud.push(s.id);
        } else {
            local.push(s.id);
        }
    }
    (local, cloud)
}

fn status(path: &std::path::Path, id: i64) -> SegmentStatus {
    Project::open(path).unwrap().segment(id).unwrap().status
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + common::WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "等待超时：{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn cloud_halted(e: &RenderEvent) -> bool {
    matches!(e, RenderEvent::CloudPaused { .. })
}

fn rate_limited(retry_after: Option<Duration>) -> SynthError {
    SynthError::RateLimited {
        message: "火山引擎限流（并发超限）".into(),
        retry_after,
    }
}

#[test]
fn persistent_rate_limit_bounds_cloud_requests_and_local_continues() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 30);
    let ch = common::chapter_ids(&path)[0];
    let (local_ids, cloud_ids) = split_voices(&path, ch);
    let limiting = Arc::new(AtomicBool::new(true));
    let flag = limiting.clone();
    let local = Arc::new(FakeEngine::new(5));
    let cloud = Arc::new(FakeEngine::with(
        5,
        Box::new(move |_, _| flag.load(Ordering::SeqCst).then(|| rate_limited(None))),
    ));
    let rec = Arc::new(Recorder::default());
    let max_limited = 6;
    let r = start(&path, &local, &cloud, fast_policy(max_limited), &rec);
    r.enqueue_chapter(ch).unwrap();

    rec.wait("云端限流暂停", |events| {
        events.iter().any(cloud_halted)
    });
    wait_until("本机句全部完成", || {
        local_ids
            .iter()
            .all(|&id| status(&path, id) == SegmentStatus::Ready)
    });
    // 暂停后不再发云端请求
    std::thread::sleep(Duration::from_millis(100));
    let calls = cloud.calls();
    assert!(
        calls <= max_limited + 4,
        "云端请求数 {calls} 超过上限（预算 {max_limited} + 并发 4）"
    );
    assert_eq!(local.calls() as usize, local_ids.len(), "本机句各合成一次");
    let paused: Vec<_> = rec
        .events()
        .into_iter()
        .filter_map(|e| match e {
            RenderEvent::CloudPaused {
                reason,
                detail,
                limited_requests,
            } => Some((reason, detail, limited_requests)),
            _ => None,
        })
        .collect();
    assert_eq!(paused.len(), 1, "只通知一次：{paused:?}");
    let (reason, detail, limited) = &paused[0];
    assert_eq!(*reason, CloudPauseReason::RateLimited);
    assert!(detail.contains("限流"), "{detail}");
    assert_eq!(*limited, max_limited + 1);
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::EngineUnavailable { .. })),
        0,
        "不是本机引擎不可用"
    );
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::SegmentFailed { .. })),
        0,
        "限流不计句子失败"
    );
    assert!(cloud_ids.iter().all(|&id| matches!(
        status(&path, id),
        SegmentStatus::Pending | SegmentStatus::Stale
    )));

    // 继续：限流解除后云端句照常完成
    limiting.store(false, Ordering::SeqCst);
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert!(common::all_ready(&path, ch));
}

#[test]
fn rate_limit_reduces_cloud_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 24);
    let ch = common::chapter_ids(&path)[0];
    split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(1));
    // 第一波 4 个请求全部被限流，之后都成功；记录限流之后的在飞峰值
    let after = Arc::new(Mutex::new(Vec::<u32>::new()));
    let cloud = Arc::new(FakeEngine::with(
        20,
        Box::new(move |_, n| (n <= 4).then(|| rate_limited(None))),
    ));
    let probe = cloud.clone();
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, fast_policy(20), &rec);
    r.enqueue_chapter(ch).unwrap();
    let seen = after.clone();
    let watcher = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && probe.completed.load(Ordering::SeqCst) < 3 {
            if probe.calls() > 4 {
                seen.lock()
                    .unwrap()
                    .push(probe.in_flight.load(Ordering::SeqCst));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    rec.wait_chapter(ch);
    watcher.join().unwrap();
    common::shutdown(r);
    let peak = after.lock().unwrap().iter().copied().max().unwrap_or(0);
    assert!(peak <= 2, "限流后云端并发应降到一半以下，实际 {peak}");
    assert!(common::all_ready(&path, ch));
    assert_eq!(rec.count(cloud_halted), 0);
}

#[test]
fn same_wave_extension_wakes_cloud_without_another_command() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    Project::open(&path)
        .unwrap()
        .set_default_voice_id(Some(VOLC))
        .unwrap();
    let times = Arc::new(Mutex::new(Vec::new()));
    let log = times.clone();
    let wait = Duration::from_millis(100);
    let cloud = Arc::new(FakeEngine::with(
        1,
        Box::new(move |_, _| {
            let mut log = log.lock().unwrap();
            log.push(Instant::now());
            match log.len() {
                1 => Some(rate_limited(None)),
                2 => Some(rate_limited(Some(wait))),
                _ => None,
            }
        }),
    ));
    let rec = Arc::new(Recorder::default());
    let local = Arc::new(FakeEngine::new(1));
    let r = start(&path, &local, &cloud, fast_policy(8), &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let times = times.lock().unwrap();
    assert_eq!(times.len(), 4);
    assert!(times[2] - times[1] >= wait, "提前重发了同一波请求");
    let events = rec.events();
    assert!(
        !events
            .iter()
            .skip_while(|e| !matches!(e, RenderEvent::SegmentStarted { .. }))
            .take_while(|e| !matches!(e, RenderEvent::ChapterReady { .. }))
            .any(|e| matches!(e, RenderEvent::Idle))
    );
}

#[test]
fn halted_cloud_does_not_hide_local_tail_or_start_next_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 2048);
    let chapters = common::chapter_ids(&path);
    let p = Project::open(&path).unwrap();
    p.set_default_voice_id(Some(VOLC)).unwrap();
    let tail = p.segments(chapters[0], 2041, 8).unwrap();
    let next = p.segments(chapters[1], 0, 1).unwrap();
    for s in tail.iter().chain(&next) {
        p.set_segment_voice_override(s.id, Some(common::VOICE))
            .unwrap();
    }
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, _| Some(rate_limited(None))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, fast_policy(0), &rec);
    r.enqueue_chapter(chapters[0]).unwrap();
    rec.wait("云端暂停后本机完成", |events| {
        events.iter().any(cloud_halted) && events.last() == Some(&RenderEvent::Idle)
    });
    common::shutdown(r);
    assert_eq!(local.calls(), 8);
    assert!(
        tail.iter()
            .all(|s| p.segment(s.id).unwrap().status == SegmentStatus::Ready)
    );
    assert_ne!(p.segment(next[0].id).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.queued_job_chapters().unwrap(), vec![chapters[0]]);
}

#[test]
fn respects_retry_after() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let (_, cloud_ids) = split_voices(&path, ch);
    assert_eq!(cloud_ids.len(), 1);
    let times = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let log = times.clone();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::with(
        1,
        Box::new(move |_, n| {
            log.lock().unwrap().push(Instant::now());
            (n == 1).then(|| rate_limited(Some(Duration::from_millis(300))))
        }),
    ));
    let rec = Arc::new(Recorder::default());
    let mut policy = fast_policy(10);
    policy.backoff_max = Duration::from_secs(1);
    let r = start(&path, &local, &cloud, policy, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let t = times.lock().unwrap().clone();
    assert_eq!(t.len(), 2);
    let gap = t[1] - t[0];
    assert!(
        gap >= Duration::from_millis(290),
        "没等服务端建议的时间：{gap:?}"
    );
}

#[test]
fn cloud_unavailable_only_pauses_cloud() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 12);
    let ch = common::chapter_ids(&path)[0];
    let (local_ids, cloud_ids) = split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(5));
    let cloud = Arc::new(FakeEngine::with(
        5,
        Box::new(|_, _| Some(SynthError::Unavailable("火山引擎拒绝了凭据".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, fast_policy(10), &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("云端暂停", |events| {
        events.iter().any(|e| {
            matches!(e, RenderEvent::CloudPaused { reason: CloudPauseReason::Unavailable, detail, .. }
                if detail.contains("凭据"))
        })
    });
    wait_until("本机句全部完成", || {
        local_ids
            .iter()
            .all(|&id| status(&path, id) == SegmentStatus::Ready)
    });
    std::thread::sleep(Duration::from_millis(50));
    common::shutdown(r);
    assert!(cloud.calls() <= 4, "第一次不可用后不再发新请求");
    assert!(cloud_ids.iter().all(|&id| matches!(
        status(&path, id),
        SegmentStatus::Pending | SegmentStatus::Stale
    )));
}

#[test]
fn local_timeout_is_not_retried_by_renderer() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let target = common::segments(&path, ch)[1].clone();
    let text = target.text_spoken.clone();
    let local = Arc::new(FakeEngine::with(
        1,
        Box::new(move |req, _| {
            (req.text == text).then(|| SynthError::TimedOut("合成超时，工作进程已回收".into()))
        }),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &local, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("超时句失败", |events| {
        events.iter().any(|e| {
            matches!(e, RenderEvent::SegmentFailed { segment_id, will_retry: false, .. }
                if *segment_id == target.id)
        })
    });
    common::shutdown(r);
    let attempts = local
        .texts()
        .iter()
        .filter(|t| **t == target.text_spoken)
        .count();
    assert_eq!(
        attempts, 1,
        "超时句只合成一次（推理服务已在新进程里重试过）"
    );
    assert_eq!(status(&path, target.id), SegmentStatus::Failed);
}

#[test]
fn other_keys_successes_do_not_replenish_a_failing_keys_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 12);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    p.set_default_voice_id(Some(VOLC)).unwrap();
    let target = common::segments(&path, ch)[0].text_spoken.clone();
    let first = target.clone();
    let engine = Arc::new(FakeEngine::with(
        5,
        Box::new(move |req, _| (req.text == first).then(|| rate_limited(None))),
    ));
    let rec = Arc::new(Recorder::default());
    let mut policy = fast_policy(20);
    policy.max_backoffs = 1;
    let r = start(&path, &Arc::new(FakeEngine::new(1)), &engine, policy, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("同键达到重试上限", |events| {
        events.iter().any(cloud_halted)
    });
    assert_eq!(engine.texts().iter().filter(|s| **s == target).count(), 2);
    assert_eq!(r.cloud_metrics().unwrap().retries, 1);
    common::shutdown(r);
}

#[test]
fn slow_response_uses_up_the_retry_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let (_, ids) = split_voices(&path, ch);
    let engine = Arc::new(FakeEngine::with(
        50,
        Box::new(|_, _| Some(rate_limited(None))),
    ));
    let rec = Arc::new(Recorder::default());
    let mut policy = fast_policy(20);
    policy.max_total_backoff = Duration::from_millis(30);
    let r = start(&path, &Arc::new(FakeEngine::new(1)), &engine, policy, &rec);
    r.enqueue_preview(ids);
    rec.wait("首请求已用完重试时间", |events| {
        events.iter().any(cloud_halted)
    });
    let m = r.cloud_metrics().unwrap();
    assert_eq!((m.logical_calls, m.retries, m.reserved_micro), (1, 0, 0));
    assert!(m.attempt_ms >= 50);
    assert_eq!(engine.calls(), 1);
    common::shutdown(r);
}
