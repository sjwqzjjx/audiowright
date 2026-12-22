// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出持有清理锁时，渲染循环里的清理跳过本轮，不阻塞调度。

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use aw_project::Project;
use common::{FakeEngine, Recorder};

#[test]
fn gc_skips_while_export_holds_cleanup_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    let exporter = Project::open(&path).unwrap();
    let guard = exporter.lock_cache_cleanup().unwrap();
    let t = Instant::now();
    let stats = r.gc_cache().unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "清理不应等导出");
    assert_eq!(stats.removed_files, 0);
    assert!(
        stats.skipped,
        "导出持锁时要标明本轮跳过，界面才能区分“没有可删的”"
    );
    // 渲染照常进行
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    drop(guard);
    assert!(!r.gc_cache().unwrap().skipped, "锁释放后正常清理");
    common::shutdown(r);
}
