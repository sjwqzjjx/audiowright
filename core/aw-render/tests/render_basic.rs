// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 调度循环的基本路径：排队渲染、缓存命中、只重做改动的句子、停顿句、并发上限。

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use aw_project::{Project, SegmentKind, SegmentStatus};
use aw_render::RenderEvent;
use common::{FakeEngine, Recorder};

#[test]
fn renders_enqueued_chapter_and_writes_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 5);
    let ch = common::chapter_ids(&path);
    let engine = Arc::new(FakeEngine::new(5));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    assert_eq!(r.enqueue_chapter(ch[0]).unwrap(), 1);
    assert_eq!(r.enqueue_chapter(ch[0]).unwrap(), 0);
    rec.wait_chapter(ch[0]);
    rec.wait_idle_after(1);
    common::shutdown(r);

    let segs = common::segments(&path, ch[0]);
    assert_eq!(segs.len(), 6);
    assert_eq!(engine.calls(), 6);
    let p = Project::open(&path).unwrap();
    for s in &segs {
        assert_eq!(s.status, SegmentStatus::Ready);
        let file = p.segment_audio_path(s.id).unwrap().expect("缓存文件");
        assert!(file.is_file());
    }
    // 请求带上了声音、引擎语言名和非零种子
    let req = engine.requests.lock().unwrap()[0].clone();
    assert_eq!(req.voice_id, common::VOICE);
    assert_eq!(req.language, "chinese");
    assert_ne!(req.seed, 0);
    // 每句先 Started 后 Ready
    let events = rec.events();
    for s in &segs {
        let started = events.iter().position(|e| {
            *e == RenderEvent::SegmentStarted {
                segment_id: s.id,
                chapter_id: ch[0],
            }
        });
        let ready = events.iter().position(|e| {
            matches!(e, RenderEvent::SegmentReady { segment_id, cached: false, .. } if *segment_id == s.id)
        });
        assert!(started.unwrap() < ready.unwrap());
    }
    assert_eq!(p.queue().unwrap()[0].state, aw_project::JobState::Done);
    // 没排队的章不动
    assert!(
        common::segments(&path, ch[1])
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
}

#[test]
fn cache_hit_skips_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 5);

    // 状态丢了（比如被标为 Stale），文件还在 → 不调用引擎
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute("UPDATE segment SET status = 'Stale'", [])
        .unwrap();
    let engine2 = Arc::new(FakeEngine::new(1));
    let rec2 = Arc::new(Recorder::default());
    let r = common::start(&path, &engine2, &rec2, 2);
    r.enqueue_chapter(ch).unwrap();
    rec2.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine2.calls(), 0);
    assert_eq!(
        rec2.count(|e| matches!(e, RenderEvent::SegmentReady { cached: true, .. })),
        5
    );
    // 命中时沿用同键句子记录的模型
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    let models: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM segment WHERE model_id = 'fake-small'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(models, 5);
}

#[test]
fn edit_one_sentence_rerenders_only_it_and_revert_hits_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    assert_eq!(engine.calls(), 5);

    let p = Project::open(&path).unwrap();
    let target = common::segments(&path, ch)[2].clone();
    let new = p.update_segment_text(target.id, "改过的一句。").unwrap();
    rec.clear();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    assert_eq!(engine.calls(), 6);
    assert_eq!(engine.texts().last().unwrap(), "改过的一句。");

    // 改回原文：键与最初相同，命中旧缓存
    p.update_segment_text(new[0].id, &target.text_raw).unwrap();
    rec.clear();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 6);
    assert!(common::all_ready(&path, ch));
}

#[test]
fn pause_segments_ready_without_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project_from(
        dir.path(),
        "第1章 开始\n\u{3000}\u{3000}甲。[pause 400ms]乙。\n",
    );
    let ch = common::chapter_ids(&path)[0];
    let pause = common::segments(&path, ch)
        .into_iter()
        .find(|s| s.kind == SegmentKind::Pause)
        .expect("停顿句");
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 3);
    assert!(rec.events().contains(&RenderEvent::SegmentReady {
        segment_id: pause.id,
        chapter_id: ch,
        duration_ms: 400,
        cached: true,
    }));
    assert_eq!(
        Project::open(&path)
            .unwrap()
            .segment_audio_path(pause.id)
            .unwrap(),
        None
    );
}

#[test]
fn concurrency_never_exceeded() {
    for concurrency in [1u32, 2, 3] {
        let dir = tempfile::tempdir().unwrap();
        let path = common::make_project(dir.path(), 2, 8);
        let engine = Arc::new(FakeEngine::new(15));
        let rec = Arc::new(Recorder::default());
        let r = common::start(&path, &engine, &rec, concurrency);
        r.enqueue_book().unwrap();
        for ch in common::chapter_ids(&path) {
            rec.wait_chapter(ch);
        }
        common::shutdown(r);
        assert_eq!(engine.peak.load(Ordering::SeqCst), concurrency);
        assert_eq!(engine.calls(), 18);
    }
}

#[test]
fn non_narrated_chapter_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    Project::open(&path)
        .unwrap()
        .set_chapter_narrate(ch[1], false)
        .unwrap();
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    assert_eq!(r.enqueue_book().unwrap(), 1);
    assert_eq!(r.enqueue_chapter(ch[1]).unwrap(), 1);
    rec.wait_chapter(ch[0]);
    rec.wait_idle_after(1);
    common::shutdown(r);
    assert_eq!(engine.calls(), 4);
    assert!(
        common::segments(&path, ch[1])
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
    // 不朗读的章任务直接结束，不发 ChapterReady
    let q = Project::open(&path).unwrap().queue().unwrap();
    assert!(q.iter().all(|j| j.state == aw_project::JobState::Done));
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::ChapterReady { .. })),
        1
    );
}
