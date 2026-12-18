// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 失败重试、引擎不可用暂停、取消、暂停、断点续做、渲染中改字。

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use aw_project::{JobState, Project, SegmentStatus};
use aw_render::{RenderEvent, SynthError};
use common::{FakeEngine, Recorder};

fn ready_events(rec: &Recorder) -> usize {
    rec.count(|e| matches!(e, RenderEvent::SegmentReady { .. }))
}

fn started_events(rec: &Recorder) -> usize {
    rec.count(|e| matches!(e, RenderEvent::SegmentStarted { .. }))
}

fn cache_files(path: &std::path::Path) -> Vec<String> {
    let root = path.join("cache/audio");
    let Ok(dirs) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    dirs.flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap())
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn failed_retries_twice_then_marks_failed() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let target = common::segments(&path, ch)[2].clone();
    let bad = target.text_spoken.clone();
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(move |req, _| (req.text == bad).then(|| SynthError::Failed("boom".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("失败三次", |e| {
        e.iter().any(|x| {
            matches!(
                x,
                RenderEvent::SegmentFailed {
                    will_retry: false,
                    ..
                }
            )
        })
    });
    rec.wait_idle_after(1);
    common::shutdown(r);

    let retries: Vec<bool> = rec
        .events()
        .iter()
        .filter_map(|e| match e {
            RenderEvent::SegmentFailed {
                segment_id,
                will_retry,
                message,
                ..
            } if *segment_id == target.id => {
                assert!(message.contains("boom"));
                Some(*will_retry)
            }
            _ => None,
        })
        .collect();
    assert_eq!(retries, vec![true, true, false]);
    assert_eq!(
        engine
            .texts()
            .iter()
            .filter(|t| **t == target.text_spoken)
            .count(),
        3
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(p.segment(target.id).unwrap().status, SegmentStatus::Failed);
    let error: String = rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row(
            "SELECT error FROM segment WHERE id = ?1",
            [target.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(error.contains("boom"));
    // 其他句照常就绪；章没全就绪所以不发 ChapterReady，但任务结束
    assert_eq!(p.chapter_render_status(ch).unwrap().ready, 3);
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::ChapterReady { .. })),
        0
    );
    assert_eq!(p.queue().unwrap()[0].state, JobState::Done);
    assert_eq!(p.progress_counts().unwrap(), (0, 3, 1));
}

#[test]
fn unavailable_pauses_until_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::with(
        1,
        Box::new(|_, n| (n == 1).then(|| SynthError::Unavailable("服务没启动".into()))),
    ));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("不可用", |e| {
        e.contains(&RenderEvent::EngineUnavailable {
            message: "服务没启动".into(),
        })
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(engine.calls(), 1);
    assert!(
        common::segments(&path, ch)
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 5);
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::SegmentFailed { .. })),
        0
    );
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::EngineUnavailable { .. })),
        1
    );
}

#[test]
fn cancel_all_stops_and_discards() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 6);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(300));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("两句开始", |e| {
        e.iter()
            .filter(|x| matches!(x, RenderEvent::SegmentStarted { .. }))
            .count()
            == 2
    });
    r.cancel_all();
    rec.wait("取消后空闲", |e| e.last() == Some(&RenderEvent::Idle));
    std::thread::sleep(Duration::from_millis(500));
    // 不再提交新句；在飞的被中止（引擎侧 future 已丢弃），结果不写缓存。
    // 中止发生在引擎 future 第一次被轮询之前时，引擎根本不会被调用，所以是“至多 2 次”
    assert!(engine.calls() <= 2);
    assert_eq!(engine.in_flight.load(Ordering::SeqCst), 0);
    assert_eq!(engine.completed.load(Ordering::SeqCst), 0);
    assert_eq!(ready_events(&rec), 0);
    assert!(cache_files(&path).is_empty(), "{:?}", cache_files(&path));
    assert!(
        common::segments(&path, ch)
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(p.queue().unwrap()[0].state, JobState::Cancelled);
    common::shutdown(r);
}

#[test]
fn cancel_chapter_only_that_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let engine = Arc::new(FakeEngine::new(50));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_book().unwrap();
    rec.wait("第一句开始", |e| {
        e.iter()
            .any(|x| matches!(x, RenderEvent::SegmentStarted { .. }))
    });
    r.cancel_chapter(ch[0]);
    rec.wait_chapter(ch[1]);
    common::shutdown(r);
    assert!(
        common::segments(&path, ch[0])
            .iter()
            .all(|s| s.status == SegmentStatus::Pending)
    );
    assert!(common::all_ready(&path, ch[1]));
    let q = Project::open(&path).unwrap().queue().unwrap();
    let state = |id| q.iter().find(|j| j.chapter_id == id).unwrap().state;
    assert_eq!(
        (state(ch[0]), state(ch[1])),
        (JobState::Cancelled, JobState::Done)
    );
}

#[test]
fn pause_finishes_in_flight_then_stops() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 6);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(100));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("两句开始", |e| {
        e.iter()
            .filter(|x| matches!(x, RenderEvent::SegmentStarted { .. }))
            .count()
            == 2
    });
    r.pause();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(engine.calls(), 2);
    assert_eq!(ready_events(&rec), 2);
    assert_eq!(started_events(&rec), 2);
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine.calls(), 7);
}

#[test]
fn resume_after_drop_does_not_redo_ready() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 10);
    let ch = common::chapter_ids(&path)[0];
    let engine = Arc::new(FakeEngine::new(30));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("三句就绪", |e| {
        e.iter()
            .filter(|x| matches!(x, RenderEvent::SegmentReady { .. }))
            .count()
            >= 3
    });
    drop(r);
    std::thread::sleep(Duration::from_millis(200));
    let ready_before = common::segments(&path, ch)
        .iter()
        .filter(|s| s.status == SegmentStatus::Ready)
        .count() as u32;
    assert!(ready_before >= 3);
    assert!(
        common::segments(&path, ch)
            .iter()
            .all(|s| s.status != SegmentStatus::Rendering)
    );
    // 任务还在排队：新渲染器不用重新排队就接着做
    let engine2 = Arc::new(FakeEngine::new(1));
    let rec2 = Arc::new(Recorder::default());
    let r = common::start(&path, &engine2, &rec2, 1);
    rec2.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(engine2.calls(), 11 - ready_before);
}

#[test]
fn edit_during_render_rerenders() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 5);
    let ch = common::chapter_ids(&path)[0];
    let last = common::segments(&path, ch).last().unwrap().id;
    let engine = Arc::new(FakeEngine::new(50));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("第一句就绪", |e| {
        e.iter()
            .any(|x| matches!(x, RenderEvent::SegmentReady { .. }))
    });
    // 界面那条连接同时写：等锁而不是报错
    Project::open(&path)
        .unwrap()
        .update_segment_text(last, "渲染中改的句子。")
        .unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert!(engine.texts().iter().any(|t| t == "渲染中改的句子。"));
    assert!(common::all_ready(&path, ch));
}
