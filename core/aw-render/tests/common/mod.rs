// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试辅助：生成小书建项目、可配置的假引擎、记录事件的监听器。

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aw_project::{CreateOptions, Project, SegmentInfo, SegmentStatus, Structure, create_project};
use aw_render::{
    RenderEvent, RenderListener, Renderer, RendererConfig, Synth, SynthAudio, SynthError,
    SynthRequest,
};

pub const VOICE: &str = "qwen3:Vivian";
pub const PROFILE: &str = "fake-small";
pub const WAIT: Duration = Duration::from_secs(20);

/// `chapters` 章，每章 `per` 个单句段落。
pub fn book_text(chapters: usize, per: usize) -> String {
    let mut s = String::new();
    for i in 1..=chapters {
        s.push_str(&format!("第{i}章 标题{i}\n"));
        for j in 1..=per {
            s.push_str(&format!("\u{3000}\u{3000}第{i}章第{j}句。\n"));
        }
    }
    s
}

pub fn make_project_from(dir: &Path, text: &str) -> PathBuf {
    let src = dir.join("书.txt");
    std::fs::write(&src, text).unwrap();
    let book = aw_import::open_source(&src).unwrap();
    let dest = dir.join("书.awproj");
    let opts = CreateOptions {
        structure: Structure::Flat,
        language: None,
    };
    create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    dest
}

pub fn make_project(dir: &Path, chapters: usize, per: usize) -> PathBuf {
    make_project_from(dir, &book_text(chapters, per))
}

pub fn chapter_ids(path: &Path) -> Vec<i64> {
    Project::open(path)
        .unwrap()
        .chapters()
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect()
}

pub fn segments(path: &Path, chapter: i64) -> Vec<SegmentInfo> {
    Project::open(path)
        .unwrap()
        .segments(chapter, 0, 100_000)
        .unwrap()
}

pub fn all_ready(path: &Path, chapter: i64) -> bool {
    segments(path, chapter)
        .iter()
        .all(|s| s.status == SegmentStatus::Ready)
}

type Behavior = Box<dyn Fn(&SynthRequest, u32) -> Option<SynthError> + Send + Sync>;

/// 假引擎：每次调用睡 `delay`，返回 `samples` 个采样；`behavior(请求, 第几次调用)` 返回错误时失败。
/// 记录调用数、在飞数峰值和所有请求。在飞计数用守卫维护，请求被中止时也会减回去。
pub struct FakeEngine {
    pub delay: Duration,
    pub samples: usize,
    pub behavior: Behavior,
    pub calls: AtomicU32,
    pub in_flight: AtomicU32,
    pub peak: AtomicU32,
    pub completed: AtomicU32,
    pub requests: Mutex<Vec<SynthRequest>>,
    /// 文字等于它的请求一直卡住，直到 `release()`（模拟正在合成的长句）。
    pub hold: Mutex<Option<String>>,
}

impl FakeEngine {
    pub fn new(delay_ms: u64) -> Self {
        Self::with(delay_ms, Box::new(|_, _| None))
    }

    pub fn with(delay_ms: u64, behavior: Behavior) -> Self {
        Self {
            delay: Duration::from_millis(delay_ms),
            samples: 2400,
            behavior,
            calls: AtomicU32::new(0),
            in_flight: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            completed: AtomicU32::new(0),
            requests: Mutex::new(Vec::new()),
            hold: Mutex::new(None),
        }
    }

    /// 卡住文字为 `text` 的请求。
    pub fn hold(&self, text: &str) {
        *self.hold.lock().unwrap() = Some(text.to_string());
    }

    pub fn release(&self) {
        *self.hold.lock().unwrap() = None;
    }

    fn held(&self, text: &str) -> bool {
        self.hold.lock().unwrap().as_deref() == Some(text)
    }

    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn texts(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.text.clone())
            .collect()
    }
}

struct InFlightGuard<'a>(&'a AtomicU32);

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Synth for FakeEngine {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.requests.lock().unwrap().push(req.clone());
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let _guard = InFlightGuard(&self.in_flight);
        while self.held(&req.text) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(self.delay).await;
        if let Some(e) = (self.behavior)(&req, n) {
            return Err(e);
        }
        let mut pcm = Vec::with_capacity(self.samples * 4);
        for i in 0..self.samples {
            pcm.extend_from_slice(&((i as f32 * 0.01).sin() * 0.5).to_le_bytes());
        }
        self.completed.fetch_add(1, Ordering::SeqCst);
        Ok(SynthAudio {
            sample_rate: 24_000,
            model_id: "fake-small".into(),
            pcm_f32le: pcm,
        })
    }
}

#[derive(Default)]
pub struct Recorder {
    events: Mutex<Vec<RenderEvent>>,
    cv: Condvar,
}

impl RenderListener for Recorder {
    fn on_event(&self, event: RenderEvent) {
        self.events.lock().unwrap().push(event);
        self.cv.notify_all();
    }
}

impl Recorder {
    pub fn events(&self) -> Vec<RenderEvent> {
        self.events.lock().unwrap().clone()
    }

    pub fn count(&self, pred: impl Fn(&RenderEvent) -> bool) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| pred(e))
            .count()
    }

    /// 等到事件列表满足条件；超时 panic。
    pub fn wait(&self, what: &str, pred: impl Fn(&[RenderEvent]) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut events = self.events.lock().unwrap();
        while !pred(&events) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "等待超时：{what}；事件：{:?}", *events);
            events = self.cv.wait_timeout(events, left).unwrap().0;
        }
    }

    pub fn wait_chapter(&self, chapter: i64) {
        self.wait("ChapterReady", |e| {
            e.contains(&RenderEvent::ChapterReady {
                chapter_id: chapter,
            })
        });
    }

    /// 等到最后一个事件是 Idle（之前至少发生过 `after` 个事件）。
    pub fn wait_idle_after(&self, after: usize) {
        self.wait("Idle", |e| {
            e.len() > after && e.last() == Some(&RenderEvent::Idle)
        });
    }

    pub fn clear(&self) {
        self.events.lock().unwrap().clear();
    }
}

pub fn config(concurrency: u32) -> RendererConfig {
    RendererConfig {
        concurrency,
        voice_id_default: VOICE.into(),
        lookahead: 8,
        model_profile: PROFILE.into(),
        ..Default::default()
    }
}

pub fn start(
    path: &Path,
    engine: &Arc<FakeEngine>,
    rec: &Arc<Recorder>,
    concurrency: u32,
) -> Renderer {
    Renderer::start(path, engine.clone(), rec.clone(), config(concurrency)).unwrap()
}

/// 在测试线程上等渲染器停下。
pub fn shutdown(r: Renderer) {
    futures::executor::block_on(r.shutdown());
}
