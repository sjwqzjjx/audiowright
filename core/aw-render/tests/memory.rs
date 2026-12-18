// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染 2000 句：任何时刻在世的整句音频缓冲 ≤ 并发数；进度事件间隔 ≥ 250 ms。
//! 单独一个测试二进制，用全局分配器统计“恰好等于假引擎 PCM 大小”的在世分配。

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aw_render::{RenderEvent, RenderListener, Renderer};
use common::FakeEngine;

const SAMPLES: usize = 24_000;
const PCM_BYTES: usize = SAMPLES * 4;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

impl Counting {
    fn track_alloc(size: usize) {
        if size == PCM_BYTES {
            let now = LIVE.fetch_add(1, Ordering::SeqCst) + 1;
            PEAK.fetch_max(now, Ordering::SeqCst);
        }
    }

    fn track_free(size: usize) {
        if size == PCM_BYTES {
            LIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

// SAFETY: 只在系统分配器外面加计数，分配和释放本身全部转给 System。
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::track_alloc(layout.size());
        // SAFETY: 调用方保证 layout 合法，原样转给 System。
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        Self::track_free(layout.size());
        // SAFETY: ptr 由本分配器（即 System）按同一 layout 分配。
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        Self::track_free(layout.size());
        Self::track_alloc(new_size);
        // SAFETY: 同 dealloc；new_size 由调用方保证合法。
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[derive(Default)]
struct Timed {
    events: Mutex<Vec<(Instant, RenderEvent)>>,
}

impl RenderListener for Timed {
    fn on_event(&self, event: RenderEvent) {
        self.events.lock().unwrap().push((Instant::now(), event));
    }
}

#[test]
fn two_thousand_segments_bounded_memory_and_throttled_progress() {
    let dir = tempfile::tempdir().unwrap();
    // 20 章 × (1 标题 + 99 句) = 2000 句
    let path = common::make_project(dir.path(), 20, 99);
    let chapters = common::chapter_ids(&path);
    let mut engine = FakeEngine::new(0);
    engine.samples = SAMPLES;
    let engine = Arc::new(engine);
    let listener = Arc::new(Timed::default());
    let concurrency = 2;
    let r = Renderer::start(
        &path,
        engine.clone(),
        listener.clone(),
        common::config(concurrency),
    )
    .unwrap();
    PEAK.store(LIVE.load(Ordering::SeqCst), Ordering::SeqCst);
    assert_eq!(r.enqueue_book().unwrap(), 20);
    let started = Instant::now();
    loop {
        let done = listener
            .events
            .lock()
            .unwrap()
            .last()
            .is_some_and(|(_, e)| *e == RenderEvent::Idle)
            && engine.calls() == 2000;
        if done {
            break;
        }
        assert!(started.elapsed().as_secs() < 300, "2000 句渲染超时");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    futures::executor::block_on(r.shutdown());

    assert_eq!(engine.calls(), 2000);
    let peak = PEAK.load(Ordering::SeqCst);
    println!("在世整句音频缓冲峰值：{peak}");
    assert!(peak >= 1, "计数器没有统计到音频缓冲");
    assert!(
        peak <= concurrency as usize,
        "峰值 {peak} 超过并发数 {concurrency}"
    );
    for ch in chapters {
        assert!(common::all_ready(&path, ch));
    }

    let events = listener.events.lock().unwrap();
    let progress: Vec<(Instant, &RenderEvent)> = events
        .iter()
        .filter(|(_, e)| matches!(e, RenderEvent::Progress { .. }))
        .map(|(t, e)| (*t, e))
        .collect();
    assert!(progress.len() >= 2);
    for w in progress.windows(2) {
        let gap = w[1].0 - w[0].0;
        // 时间戳在回调里取，比调度器的计时晚一点点，留 5 ms 余量
        assert!(gap.as_millis() >= 245, "进度事件间隔 {gap:?} < 250 ms");
    }
    // 最后一个进度是最终数字，并且在 Idle 之前
    assert_eq!(
        *progress.last().unwrap().1,
        RenderEvent::Progress {
            queued_segments: 0,
            ready_segments: 2000,
            failed_segments: 0,
        }
    );
    assert_eq!(events.last().unwrap().1, RenderEvent::Idle);
}
