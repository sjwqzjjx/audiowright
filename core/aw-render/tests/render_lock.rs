// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 同一项目同一时间只能有一个渲染器；第二个 start 明确报错，也不能把第一个正在合成的句子复位。

mod common;

use std::sync::Arc;

use aw_project::{Project, ProjectError, SegmentStatus};
use aw_render::{RenderEvent, Renderer};
use common::{FakeEngine, Recorder};

#[test]
fn second_renderer_on_same_project_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let seg = common::segments(&path, ch)[1].clone();
    let engine = Arc::new(FakeEngine::new(1));
    engine.hold(&seg.text_spoken);
    let rec = Arc::new(Recorder::default());
    let r1 = common::start(&path, &engine, &rec, 1);
    r1.enqueue_chapter(ch).unwrap();
    rec.wait("卡住的句子开始合成", |e| {
        e.contains(&RenderEvent::SegmentStarted {
            segment_id: seg.id,
            chapter_id: ch,
        })
    });

    let engine2 = Arc::new(FakeEngine::new(1));
    let rec2 = Arc::new(Recorder::default());
    let second = Renderer::start(&path, engine2.clone(), rec2, common::config(1));
    assert!(
        matches!(second, Err(ProjectError::Busy(_))),
        "第二个渲染器应被拒绝"
    );
    // 界面另开一个 Project、第二个渲染器启动失败，都不能把正在合成的句子复位
    let ui = Project::open(&path).unwrap();
    assert_eq!(ui.segment(seg.id).unwrap().status, SegmentStatus::Rendering);
    drop(ui);

    engine.release();
    rec.wait_chapter(ch);
    // shutdown 返回时锁已释放，马上就能再启动
    common::shutdown(r1);
    let r2 = common::start(&path, &engine2, &Arc::new(Recorder::default()), 1);
    common::shutdown(r2);
    assert_eq!(engine2.calls(), 0);
    assert_eq!(
        engine
            .texts()
            .iter()
            .filter(|t| **t == seg.text_spoken)
            .count(),
        1
    );
}

#[test]
fn start_resets_rendering_left_by_crash() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute("UPDATE segment SET status = 'Rendering'", [])
        .unwrap();
    drop(conn);
    // 打开项目不复位（可能有渲染器正在跑）
    let p = Project::open(&path).unwrap();
    assert!(
        p.segments(ch, 0, 10)
            .unwrap()
            .iter()
            .all(|s| s.status == SegmentStatus::Rendering)
    );
    drop(p);
    // 拿到锁的渲染器启动时复位，然后照常渲染
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert!(common::all_ready(&path, ch));
}
