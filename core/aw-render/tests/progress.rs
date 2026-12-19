// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 进度在内存里增量计数：渲染过程中不周期性地全量扫描句子表。
//! 单独一个测试二进制，进程内的扫描计数不受其他测试影响。

mod common;

use std::sync::{Arc, Mutex};

use aw_project::{Project, aggregate_scans};
use aw_render::{RenderEvent, SynthError};
use common::{FakeEngine, Recorder};

/// 两个测试串行跑，扫描计数才不会互相干扰。
static SERIAL: Mutex<()> = Mutex::new(());

fn last_progress(rec: &Recorder) -> Option<(u32, u32, u32)> {
    rec.events().iter().rev().find_map(|e| match e {
        RenderEvent::Progress {
            queued_segments,
            ready_segments,
            failed_segments,
        } => Some((*queued_segments, *ready_segments, *failed_segments)),
        _ => None,
    })
}

#[test]
fn progress_is_incremental_and_matches_full_count() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 30);
    let ch = common::chapter_ids(&path);
    let bad = common::segments(&path, ch[1])[5].text_spoken.clone();
    let engine = Arc::new(FakeEngine::with(
        15,
        Box::new(move |req, _| (req.text == bad).then(|| SynthError::Failed("坏".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    let before = aggregate_scans();
    r.enqueue_book().unwrap();
    rec.wait_chapter(ch[0]);
    rec.wait_idle_after(1);
    let scans = aggregate_scans() - before;
    common::shutdown(r);

    let progress = rec.count(|e| matches!(e, RenderEvent::Progress { .. }));
    assert!(progress >= 3, "进度事件太少：{progress}");
    // 排队时至多一次全量聚合，渲染过程中不再扫
    assert!(scans <= 1, "渲染中做了 {scans} 次全量进度扫描");
    // 增量结果与全量 SQL 一致
    let full = Project::open(&path).unwrap().progress_counts().unwrap();
    assert_eq!(last_progress(&rec), Some(full));
    assert_eq!(full, (0, 61, 1));
}

#[test]
fn progress_follows_cancel() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let engine = Arc::new(FakeEngine::new(30));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_book().unwrap();
    rec.wait("第一句就绪", |e| {
        e.iter()
            .any(|x| matches!(x, RenderEvent::SegmentReady { .. }))
    });
    r.cancel_chapter(ch[0]);
    rec.wait_chapter(ch[1]);
    rec.wait_idle_after(1);
    common::shutdown(r);
    let full = Project::open(&path).unwrap().progress_counts().unwrap();
    assert_eq!(last_progress(&rec), Some(full));
    assert_eq!(full.0, 0);
}
