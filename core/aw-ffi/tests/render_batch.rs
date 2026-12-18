// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aw_ffi::{
    CancelToken, CoreEvent, CoreEventListener, EngineError, RenderError, RenderItem, RenderResult,
    TtsAudio, TtsEngine, TtsRequest, render_batch,
};
use futures::executor::block_on;

const SAMPLES_PER_CHAR: usize = 240;

/// 假引擎：每个字 240 个采样；记录峰值并发、调用次数和完成顺序。
/// 文本含 "FAIL" 时返回 Failed，含 "CANCEL" 时返回 Cancelled，含 "SLOW" 时多睡 40 ms。
#[derive(Default)]
struct FakeEngine {
    in_flight: AtomicU32,
    peak: AtomicU32,
    calls: AtomicU32,
    finished: Mutex<Vec<String>>,
    received: Mutex<Vec<TtsRequest>>,
}

#[async_trait::async_trait]
impl TtsEngine for FakeEngine {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.received.lock().unwrap().push(req.clone());
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        // 让出执行权，给其他任务并发的机会
        let ms = if req.text.contains("SLOW") { 45 } else { 5 };
        sleep(Duration::from_millis(ms)).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.finished.lock().unwrap().push(req.text.clone());
        if req.text.contains("FAIL") {
            return Err(EngineError::Failed {
                message: format!("boom: {}", req.text),
            });
        }
        if req.text.contains("CANCEL") {
            return Err(EngineError::Cancelled);
        }
        let n = req.text.chars().count() * SAMPLES_PER_CHAR;
        let samples: Vec<f32> = (0..n).map(|i| (i as f32 * 0.05).sin()).collect();
        Ok(TtsAudio::from_samples(24_000, "fake-model", &samples))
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

/// 记录事件；`cancel_on_first_done` 时在第一个 SegmentDone 回调里取消（测试重入）。
#[derive(Default)]
struct RecordingListener {
    events: Mutex<Vec<CoreEvent>>,
    cancel_on_first_done: Option<Arc<CancelToken>>,
}

impl CoreEventListener for RecordingListener {
    fn on_event(&self, event: CoreEvent) {
        if let (CoreEvent::SegmentDone { .. }, Some(token)) = (&event, &self.cancel_on_first_done) {
            token.cancel();
        }
        self.events.lock().unwrap().push(event);
    }
}

impl RecordingListener {
    fn count(&self, pred: impl Fn(&CoreEvent) -> bool) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| pred(e))
            .count()
    }
}

fn items(texts: &[&str]) -> Vec<RenderItem> {
    texts
        .iter()
        .enumerate()
        .map(|(i, t)| RenderItem {
            text: (*t).to_string(),
            voice_id: "qwen3:vivian".into(),
            language: "chinese".into(),
            seed: i as u64,
        })
        .collect()
}

fn texts(n: usize) -> Vec<RenderItem> {
    let owned: Vec<String> = (0..n).map(|i| format!("第{i}句话")).collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    items(&refs)
}

fn run(
    engine: Arc<FakeEngine>,
    listener: Arc<RecordingListener>,
    texts: Vec<RenderItem>,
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
fn results_keep_input_order_when_completion_is_out_of_order() {
    let engine = Arc::new(FakeEngine::default());
    let t = items(&["SLOW 0", "fast 1", "fast 2"]);
    let results = run(engine.clone(), Default::default(), t, 3);
    let finished = engine.finished.lock().unwrap().clone();
    assert_eq!(
        finished.last().map(String::as_str),
        Some("SLOW 0"),
        "慢句应该最后完成"
    );
    let indexes: Vec<u32> = results.iter().map(|r| r.index).collect();
    assert_eq!(indexes, vec![0, 1, 2]);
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
    t[2].text = "FAIL here".into();
    let results = run(Default::default(), Default::default(), t, 2);
    assert!(results[2].audio.is_none());
    match &results[2].error {
        Some(RenderError::Failed { message }) => assert!(message.contains("boom"), "{message}"),
        other => panic!("预期 Failed，实际 {other:?}"),
    }
    for i in [0, 1, 3, 4] {
        assert!(results[i].audio.is_some(), "第 {i} 句应该成功");
        assert!(results[i].error.is_none());
    }
}

#[test]
fn engine_cancelled_maps_to_cancelled() {
    let mut t = texts(3);
    t[1].text = "CANCEL me".into();
    let listener = Arc::new(RecordingListener::default());
    let results = run(Default::default(), listener.clone(), t, 1);
    assert_eq!(results[1].error, Some(RenderError::Cancelled));
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentCancelled { index: 1 })),
        1
    );
}

#[test]
fn listener_gets_one_event_per_text() {
    let mut t = texts(5);
    t[2].text = "FAIL here".into();
    let listener = Arc::new(RecordingListener::default());
    run(Default::default(), listener.clone(), t, 2);
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentDone { .. })),
        4
    );
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentFailed { index: 2, .. })),
        1
    );
    assert_eq!(listener.events.lock().unwrap().len(), 5);
}

#[test]
fn segment_done_reports_duration() {
    // 10 个字 × 240 采样 / 24 kHz = 100 ms
    let listener = Arc::new(RecordingListener::default());
    run(
        Default::default(),
        listener.clone(),
        items(&["一二三四五六七八九十"]),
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

fn run_with_token(
    engine: Arc<FakeEngine>,
    listener: Arc<RecordingListener>,
    n: usize,
    concurrency: u32,
    token: Arc<CancelToken>,
) -> Vec<RenderResult> {
    block_on(render_batch(engine, listener, texts(n), concurrency, token))
}

#[test]
fn cancelled_token_stops_new_work() {
    let engine = Arc::new(FakeEngine::default());
    let listener = Arc::new(RecordingListener::default());
    let token = CancelToken::new();
    token.cancel();
    let results = run_with_token(engine.clone(), listener.clone(), 5, 2, token);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(results.len(), 5);
    for r in &results {
        assert!(r.audio.is_none());
        assert_eq!(r.error, Some(RenderError::Cancelled));
    }
    // 取消的句子也要推送事件，界面才能把状态从“排队中”更新掉
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentCancelled { .. })),
        5
    );
}

#[test]
fn cancel_from_listener_mid_batch() {
    let engine = Arc::new(FakeEngine::default());
    let token = CancelToken::new();
    let listener = Arc::new(RecordingListener {
        cancel_on_first_done: Some(token.clone()),
        ..Default::default()
    });
    let results = run_with_token(engine.clone(), listener.clone(), 5, 1, token);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert!(results[0].audio.is_some());
    assert!(
        results[1..]
            .iter()
            .all(|r| r.error == Some(RenderError::Cancelled))
    );
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentDone { .. })),
        1
    );
    assert_eq!(
        listener.count(|e| matches!(e, CoreEvent::SegmentCancelled { .. })),
        4
    );
}

#[test]
fn tts_audio_debug_does_not_dump_samples() {
    let audio = TtsAudio::from_samples(24_000, "fake-model", &vec![0.5; 10_000]);
    let text = format!("{audio:?}");
    assert!(text.len() < 120, "Debug 输出太长：{} 字节", text.len());
    assert!(text.contains("40000"), "应该包含字节数：{text}");
}

#[test]
fn render_batch_passes_each_item_through() {
    let engine = Arc::new(FakeEngine::default());
    let batch = vec![
        RenderItem {
            text: "甲".into(),
            voice_id: "qwen3:vivian".into(),
            language: "chinese".into(),
            seed: 11,
        },
        RenderItem {
            text: "乙".into(),
            voice_id: "qwen3:ryan".into(),
            language: "english".into(),
            seed: 22,
        },
        RenderItem {
            text: "丙".into(),
            voice_id: "qwen3:serena".into(),
            language: "japanese".into(),
            seed: 33,
        },
    ];
    // 并发 1，引擎收到的顺序与 index 一致
    run(engine.clone(), Default::default(), batch.clone(), 1);
    let received = engine.received.lock().unwrap().clone();
    assert_eq!(received.len(), 3);
    for (item, req) in batch.iter().zip(received.iter()) {
        assert_eq!(req.text, item.text);
        assert_eq!(req.voice_id, item.voice_id);
        assert_eq!(req.language, item.language);
        assert_eq!(req.seed, item.seed);
    }
}
