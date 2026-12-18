// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aw_ffi::{
    CancelToken, CoreEvent, CoreEventListener, EngineError, TtsAudio, TtsEngine, TtsRequest,
    render_batch,
};
use futures::executor::block_on;

const SAMPLES_PER_CHAR: usize = 240;

/// 假引擎：每个字 240 个采样；文本含 "FAIL" 时失败；记录峰值并发和调用次数。
#[derive(Default)]
struct FakeEngine {
    in_flight: AtomicU32,
    peak: AtomicU32,
    calls: AtomicU32,
}

#[async_trait::async_trait]
impl TtsEngine for FakeEngine {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        // 让出执行权，给其他任务并发的机会
        sleep(Duration::from_millis(5)).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        if req.text.contains("FAIL") {
            return Err(EngineError::Failed {
                message: format!("boom: {}", req.text),
            });
        }
        let n = req.text.chars().count() * SAMPLES_PER_CHAR;
        let samples: Vec<f32> = (0..n).map(|i| (i as f32 * 0.05).sin()).collect();
        Ok(TtsAudio::from_samples(24_000, &samples))
    }
}

/// 不依赖运行时的 sleep：在另一个线程里睡眠，完成后唤醒。
async fn sleep(d: Duration) {
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(d);
        let _ = tx.send(());
    });
    let _ = rx.await;
}

#[derive(Default)]
struct RecordingListener {
    events: Mutex<Vec<CoreEvent>>,
}

impl CoreEventListener for RecordingListener {
    fn on_event(&self, event: CoreEvent) {
        self.events.lock().unwrap().push(event);
    }
}

fn texts(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("第{i}句话")).collect()
}

fn run(
    engine: Arc<FakeEngine>,
    listener: Arc<RecordingListener>,
    texts: Vec<String>,
    concurrency: u32,
) -> Vec<aw_ffi::RenderResult> {
    block_on(render_batch(
        engine,
        listener,
        texts,
        concurrency,
        CancelToken::new(),
    ))
}

#[test]
fn results_keep_input_order() {
    let results = run(Default::default(), Default::default(), texts(5), 3);
    let indexes: Vec<u32> = results.iter().map(|r| r.index).collect();
    assert_eq!(indexes, vec![0, 1, 2, 3, 4]);
    for (i, r) in results.iter().enumerate() {
        let expected = format!("第{i}句话").chars().count() * SAMPLES_PER_CHAR;
        assert_eq!(r.audio.as_ref().unwrap().sample_count(), expected);
    }
}

#[test]
fn concurrency_is_respected() {
    let engine = Arc::new(FakeEngine::default());
    run(engine.clone(), Default::default(), texts(10), 3);
    let peak = engine.peak.load(Ordering::SeqCst);
    assert!(peak <= 3, "峰值并发 {peak} 超过 3");
    assert!(peak >= 2, "峰值并发 {peak}，没有真正并发");
}

#[test]
fn one_failure_does_not_stop_batch() {
    let mut t = texts(5);
    t[2] = "FAIL here".into();
    let results = run(Default::default(), Default::default(), t, 2);
    assert!(results[2].audio.is_none());
    assert!(results[2].error.as_ref().unwrap().contains("boom"));
    for i in [0, 1, 3, 4] {
        assert!(results[i].audio.is_some(), "第 {i} 句应该成功");
        assert!(results[i].error.is_none());
    }
}

#[test]
fn listener_gets_one_event_per_text() {
    let mut t = texts(5);
    t[2] = "FAIL here".into();
    let listener = Arc::new(RecordingListener::default());
    run(Default::default(), listener.clone(), t, 2);
    let events = listener.events.lock().unwrap();
    let done = events
        .iter()
        .filter(|e| matches!(e, CoreEvent::SegmentDone { .. }))
        .count();
    let failed: Vec<u32> = events
        .iter()
        .filter_map(|e| match e {
            CoreEvent::SegmentFailed { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(done, 4);
    assert_eq!(failed, vec![2]);
}

#[test]
fn segment_done_reports_duration() {
    // 10 个字 × 240 采样 / 24 kHz = 100 ms
    let listener = Arc::new(RecordingListener::default());
    run(
        Default::default(),
        listener.clone(),
        vec!["一二三四五六七八九十".into()],
        1,
    );
    let events = listener.events.lock().unwrap();
    assert!(matches!(
        events[0],
        CoreEvent::SegmentDone {
            index: 0,
            duration_ms: 100
        }
    ));
}

#[test]
fn zero_concurrency_is_treated_as_one() {
    let engine = Arc::new(FakeEngine::default());
    let results = run(engine.clone(), Default::default(), texts(3), 0);
    assert_eq!(results.len(), 3);
    assert_eq!(engine.peak.load(Ordering::SeqCst), 1);
}

#[test]
fn empty_input_returns_empty() {
    let engine = Arc::new(FakeEngine::default());
    let results = run(engine.clone(), Default::default(), vec![], 4);
    assert!(results.is_empty());
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn cancelled_token_stops_new_work() {
    let engine = Arc::new(FakeEngine::default());
    let token = CancelToken::new();
    token.cancel();
    let results = block_on(render_batch(
        engine.clone(),
        Arc::new(RecordingListener::default()),
        texts(5),
        2,
        token,
    ));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(results.len(), 5);
    for r in &results {
        assert!(r.audio.is_none());
        assert_eq!(r.error.as_deref(), Some("cancelled"));
    }
}
