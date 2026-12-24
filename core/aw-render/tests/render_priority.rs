// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选句顺序：播放提示 > 排队中的当前章 > 其余队列；换一版最高优先、改变种子和缓存文件。

mod common;

use std::sync::Arc;

use aw_project::cache_file;
use aw_render::RenderEvent;
use common::{FakeEngine, Recorder};

fn started_chapters(rec: &Recorder) -> Vec<i64> {
    rec.events()
        .iter()
        .filter_map(|e| match e {
            RenderEvent::SegmentStarted { chapter_id, .. } => Some(*chapter_id),
            _ => None,
        })
        .collect()
}

fn render_key(path: &std::path::Path, id: i64) -> String {
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row("SELECT render_key FROM segment WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

#[test]
fn hint_beats_focus_beats_queue() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 3, 4);
    let ch = common::chapter_ids(&path);
    let hint = common::segments(&path, ch[2])[1].id;
    let engine = Arc::new(FakeEngine::new(2));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    // 先暂停，布置好队列、当前章和播放位置后再开始
    r.pause();
    r.enqueue_chapter(ch[0]).unwrap();
    r.enqueue_chapter(ch[1]).unwrap();
    r.focus_chapter(Some(ch[1]));
    r.hint_playback(hint);
    r.resume();
    rec.wait_chapter(ch[0]);
    common::shutdown(r);
    let order = started_chapters(&rec);
    // 提示句起本章剩下 4 句，然后当前章 5 句，最后队列章 5 句
    let expected: Vec<i64> = [vec![ch[2]; 4], vec![ch[1]; 5], vec![ch[0]; 5]].concat();
    assert_eq!(order, expected);
    // 播放提示之前的那句不在提示窗口里
    assert_eq!(
        common::segments(&path, ch[2])[0].status,
        aw_project::SegmentStatus::Pending
    );
}

/// 打开没排队的章不合成；改过内容时，只有以前排队做完的章才重新合成。
#[test]
fn focus_and_edit_never_start_unrequested_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.focus_chapter(Some(ch[1]));
    r.chapter_edited(ch[1]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(engine.calls(), 0);

    r.enqueue_chapter(ch[0]).unwrap();
    rec.wait_chapter(ch[0]);
    let calls = engine.calls();
    let project = aw_project::Project::open(&path).unwrap();
    let seg = common::segments(&path, ch[0])[1].id;
    project.set_spoken_text(seg, "改过的字。").unwrap();
    rec.clear();
    r.focus_chapter(Some(ch[0]));
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(engine.calls(), calls, "只切回这一章不重做");
    r.chapter_edited(ch[0]);
    rec.wait_chapter(ch[0]);
    common::shutdown(r);
    assert_eq!(engine.calls(), calls + 1, "只重做改过的那句");
    assert!(common::all_ready(&path, ch[0]));
    assert!(started_chapters(&rec).iter().all(|&c| c == ch[0]));
}

#[test]
fn hint_window_is_limited_to_lookahead() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 10);
    let ch = common::chapter_ids(&path);
    let first = common::segments(&path, ch[0])[0].id;
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 2);
    r.hint_playback(first);
    rec.wait("提示窗口渲染完", |e| {
        e.iter()
            .filter(|x| matches!(x, RenderEvent::SegmentReady { .. }))
            .count()
            == 8
            && e.last() == Some(&RenderEvent::Idle)
    });
    common::shutdown(r);
    assert_eq!(engine.calls(), 8);
}

#[test]
fn regenerate_changes_seed_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let seg = common::segments(&path, ch)[1].id;
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    let old_key = render_key(&path, seg);
    let old_seed = engine.requests.lock().unwrap()[1].seed;
    rec.clear();
    r.regenerate(seg).unwrap();
    rec.wait("换一版完成", |e| {
        e.iter().any(|x| {
            matches!(x, RenderEvent::SegmentReady { segment_id, cached: false, .. } if *segment_id == seg)
        })
    });
    common::shutdown(r);
    let new_key = render_key(&path, seg);
    assert_ne!(new_key, old_key);
    assert!(cache_file(&path, &old_key).is_file());
    assert!(cache_file(&path, &new_key).is_file());
    let reqs = engine.requests.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    assert_eq!(reqs[4].text, reqs[1].text);
    assert_ne!(reqs[4].seed, old_seed);
    assert!(common::all_ready(&path, ch));
    // 不存在的句子报错
    drop(reqs);
}

#[test]
fn regenerate_unknown_segment_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    assert!(r.regenerate(999_999).is_err());
    common::shutdown(r);
}

/// 本机通道占满时点“换一版”：这一句要留在换一版队列里，通道空出来后照样重做（M1 行为）。
#[test]
fn regen_while_local_busy_is_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch[0]).unwrap();
    rec.wait_chapter(ch[0]);
    let seg = common::segments(&path, ch[0])[1].id;
    // 卡住第 2 章的一句，本机通道占满
    let held = common::segments(&path, ch[1])
        .into_iter()
        .find(|s| s.kind != aw_project::SegmentKind::Pause && !s.text_spoken.trim().is_empty())
        .unwrap();
    engine.hold(&held.text_spoken);
    rec.clear();
    r.enqueue_chapter(ch[1]).unwrap();
    rec.wait("开始卡住句", |e| {
        e.iter().any(|x| {
            matches!(x, RenderEvent::SegmentStarted { segment_id, .. } if *segment_id == held.id)
        })
    });
    r.regenerate(seg).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    engine.release();
    rec.wait_chapter(ch[1]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    common::shutdown(r);
    let st = common::segments(&path, ch[0])[1].status;
    assert_eq!(
        st,
        aw_project::SegmentStatus::Ready,
        "换一版的句子被丢下：{st:?}"
    );
}

/// 预设和克隆交替的一章：同类归在一起，换模型的次数大减，但最前面的句子最多等 8 句。
#[test]
fn mixed_voices_are_grouped_by_model_without_starving_the_front() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 40);
    let ch = common::chapter_ids(&path)[0];
    let clone = format!(
        "clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:1:{}",
        "a".repeat(64)
    );
    let p = aw_project::Project::open(&path).unwrap();
    let lines = common::segments(&path, ch);
    for s in lines.iter().skip(1).step_by(2) {
        p.set_segment_voice_override(s.id, Some(&clone)).unwrap();
    }
    let engine = Arc::new(FakeEngine::new(0));
    let rec = Arc::new(Recorder::default());
    let r = common::start(&path, &engine, &rec, 1);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let requests = engine.requests.lock().unwrap();
    assert_eq!(requests.len(), lines.len());
    let kinds: Vec<_> = requests
        .iter()
        .map(|r| r.voice_id.starts_with("clone:"))
        .collect();
    let switches = kinds.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(switches <= lines.len() / 4, "换了 {switches} 次模型");
    for (at, req) in requests.iter().enumerate() {
        let from = lines
            .iter()
            .position(|s| s.text_spoken == req.text)
            .unwrap();
        assert!(at <= from + 2 * 8, "第 {from} 句拖到第 {at} 个才合成");
    }
}

/// 预设、克隆、云端混用：本机通道忙时会不断取到云端句，这不能让排在前面的克隆句一直等下去。
#[test]
fn cloud_lines_do_not_reset_the_wait_limit_of_the_front_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 120);
    let ch = common::chapter_ids(&path)[0];
    let clone = format!(
        "clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:1:{}",
        "a".repeat(64)
    );
    let p = aw_project::Project::open(&path).unwrap();
    let lines = common::segments(&path, ch);
    let mut local_lines = Vec::new();
    for (i, s) in lines.iter().enumerate() {
        // 只有第二句是克隆，其余预设和云端各半
        let voice = match i {
            1 => Some(clone.as_str()),
            _ if i % 2 == 1 => Some("volc:x"),
            _ => None,
        };
        if let Some(voice) = voice {
            p.set_segment_voice_override(s.id, Some(voice)).unwrap();
        }
        if voice != Some("volc:x") {
            local_lines.push(s.text_spoken.clone());
        }
    }
    let engine = Arc::new(FakeEngine::new(3));
    let cloud = aw_render::CloudOptions {
        engine: Some(Arc::new(FakeEngine::new(3)) as Arc<dyn aw_render::Synth>),
        concurrency: 4,
        ..Default::default()
    };
    let rec = Arc::new(Recorder::default());
    let r = aw_render::Renderer::start_with_cloud(
        &path,
        engine.clone(),
        cloud,
        rec.clone(),
        common::config(1),
    )
    .unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let done = engine.texts();
    assert_eq!(done.len(), local_lines.len());
    for (at, text) in done.iter().enumerate() {
        let from = local_lines.iter().position(|t| t == text).unwrap();
        assert!(at <= from + 2 * 8, "本机第 {from} 句拖到第 {at} 个才合成");
    }
}
