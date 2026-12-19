// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 存放位置不可用（磁盘满、外置盘拔出、只读）：不计入单句重试，暂停渲染并发中文事件。

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use aw_project::SegmentStatus;
use aw_render::RenderEvent;
use common::{FakeEngine, Recorder};

fn storage_message(rec: &Recorder) -> Option<String> {
    rec.events().into_iter().find_map(|e| match e {
        RenderEvent::StorageUnavailable { message } => Some(message),
        _ => None,
    })
}

#[test]
fn unwritable_cache_pauses_without_burning_retries() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    // 缓存目录只读：写缓存时 create_dir_all 报 PermissionDenied（模拟只读卷）
    let audio = path.join("cache/audio");
    std::fs::create_dir_all(&audio).unwrap();
    std::fs::set_permissions(&audio, std::fs::Permissions::from_mode(0o555)).unwrap();

    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("存放位置不可用", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::StorageUnavailable { .. }))
    });
    std::thread::sleep(Duration::from_millis(200));

    // 引擎只被调了一次：第一次写失败就暂停，不再白跑后面的句子，也不重试这一句
    assert_eq!(engine.calls(), 1, "写缓存失败后还在合成");
    let message = storage_message(&rec).unwrap();
    assert!(message.contains("存放位置不可用"), "{message}");
    assert!(!message.contains("os error"), "{message}");
    // 句子不标失败、不计次：仍是待合成
    assert!(
        rec.count(|e| matches!(e, RenderEvent::SegmentFailed { .. })) == 0,
        "不该发失败事件"
    );
    assert!(
        common::segments(&path, ch)
            .iter()
            .all(|s| s.status != SegmentStatus::Failed)
    );

    // 修好后“重试”（resume）就继续合成完
    std::fs::set_permissions(&audio, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert!(common::all_ready(&path, ch));
}
