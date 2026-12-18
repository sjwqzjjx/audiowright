// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 大量句子直接命中缓存时，取消 / 阻塞调用也要及时得到处理（取句循环分批让出）。

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use aw_render::RenderEvent;
use common::{FakeEngine, Recorder};

const SEGMENTS: usize = 1500;

fn ready_count(rec: &Recorder) -> usize {
    rec.count(|e| matches!(e, RenderEvent::SegmentReady { .. }))
}

#[test]
fn cancel_is_prompt_while_cache_hits_stream() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, SEGMENTS);
    let ch = common::chapter_ids(&path)[0];
    let total = common::segments(&path, ch).len();
    // 先全部合成一遍，缓存里就有了
    let engine = Arc::new(FakeEngine::new(0));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 4);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    // 模拟改了一条不影响键的词典：全部置过时、内容版本 + 1
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute("UPDATE segment SET status = 'Stale', rev = rev + 1", [])
        .unwrap();

    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 4);
    let calls_before = engine.calls();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("开始命中缓存", |e| {
        e.iter()
            .any(|x| matches!(x, RenderEvent::SegmentReady { cached: true, .. }))
    });
    let t0 = Instant::now();
    r.cancel_all();
    // 阻塞调用在取消之后排队，返回时取消一定已经处理完
    r.gc_cache().unwrap();
    let latency = t0.elapsed();
    let at_cancel = ready_count(&rec);
    std::thread::sleep(Duration::from_millis(200));
    let later = ready_count(&rec);
    common::shutdown(r);

    assert_eq!(engine.calls(), calls_before, "全部应命中缓存");
    assert!(at_cancel < total, "取消前已经把 {at_cancel} 句全部做完");
    assert_eq!(later, at_cancel, "取消后还在出就绪事件");
    assert!(latency < Duration::from_millis(500), "取消等了 {latency:?}");
}
