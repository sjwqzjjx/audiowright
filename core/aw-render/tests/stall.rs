// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 设计 §11-1 卡住检测：有在飞请求、超过阈值没有新完成的句子时发一次 RenderStalled；
//! 阈值 = max(6 × 最近耗时中位数, 2 分钟)，首句完成前 10 分钟。

mod common;

use std::sync::Arc;
use std::time::Duration;

use aw_render::{RenderEvent, Renderer, StallPolicy, stall_threshold};
use common::{FakeEngine, Recorder};

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

#[test]
fn default_policy_matches_design() {
    let p = StallPolicy::default();
    assert_eq!(p.factor, 6);
    assert_eq!(p.floor, Duration::from_secs(120));
    assert_eq!(p.first, Duration::from_secs(600));
}

#[test]
fn threshold_uses_median_times_factor_with_floor() {
    let p = StallPolicy {
        factor: 6,
        floor: ms(1000),
        first: ms(5000),
    };
    assert_eq!(stall_threshold(&[], &p), ms(5000));
    // 中位数 300 → 1800
    assert_eq!(stall_threshold(&[ms(100), ms(300), ms(9000)], &p), ms(1800));
    // 很快时取下限
    assert_eq!(stall_threshold(&[ms(10), ms(20)], &p), ms(1000));
}

fn stalls(rec: &Recorder) -> Vec<u64> {
    rec.events()
        .into_iter()
        .filter_map(|e| match e {
            RenderEvent::RenderStalled { since_ms } => Some(since_ms),
            _ => None,
        })
        .collect()
}

#[test]
fn stuck_request_reports_stall_once_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(1));
    let held = common::segments(&path, ch)[1].text_spoken.clone();
    engine.hold(&held);
    let rec = Arc::new(Recorder::default());
    let mut config = common::config(1);
    config.stall = StallPolicy {
        factor: 6,
        floor: ms(100),
        first: ms(300),
    };
    let r = Renderer::start(&path, engine.clone(), rec.clone(), config).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("卡住", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::RenderStalled { .. }))
    });
    std::thread::sleep(ms(500));
    let got = stalls(&rec);
    assert_eq!(got.len(), 1, "同一次卡住只通知一次：{got:?}");
    // 第一句已经很快做完：阈值取下限 100 ms
    assert!(got[0] >= 100, "{got:?}");
    engine.release();
    rec.wait_chapter(ch);
    common::shutdown(r);
}

#[test]
fn paused_idle_renderer_never_reports_stall() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let mut config = common::config(1);
    config.stall = StallPolicy {
        factor: 6,
        floor: ms(50),
        first: ms(50),
    };
    let r = Renderer::start(&path, engine, rec.clone(), config).unwrap();
    r.pause();
    std::thread::sleep(ms(400));
    assert!(stalls(&rec).is_empty());
    common::shutdown(r);
}

#[test]
fn first_sentence_uses_longer_threshold() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(1));
    engine.hold(&common::segments(&path, ch)[0].text_spoken);
    let rec = Arc::new(Recorder::default());
    let mut config = common::config(1);
    config.stall = StallPolicy {
        factor: 6,
        floor: ms(50),
        first: ms(400),
    };
    let r = Renderer::start(&path, engine.clone(), rec.clone(), config).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("卡住", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::RenderStalled { .. }))
    });
    assert!(stalls(&rec)[0] >= 400, "{:?}", stalls(&rec));
    engine.release();
    rec.wait_chapter(ch);
    common::shutdown(r);
}
