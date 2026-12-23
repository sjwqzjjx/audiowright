// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 首选模型档位进缓存键：换档位后过时的句子真的重新合成，不命中旧档位的缓存文件。

mod common;

use std::sync::Arc;

use aw_project::{Project, SegmentStatus};
use aw_render::{RenderEvent, Renderer, RendererConfig};
use common::{FakeEngine, Recorder};

fn with_profile(profile: &str) -> RendererConfig {
    RendererConfig {
        model_profile: profile.into(),
        ..common::config(1)
    }
}

fn model_columns(path: &std::path::Path, id: i64) -> (Option<String>, Option<String>) {
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .query_row(
            "SELECT model_id, model_profile FROM segment WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

fn render_with(path: &std::path::Path, ch: i64, profile: &str) -> (Arc<FakeEngine>, Arc<Recorder>) {
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = Renderer::start(path, engine.clone(), rec.clone(), with_profile(profile)).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    (engine, rec)
}

#[test]
fn switching_profile_rerenders_stale_segments() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let n = common::segments(&path, ch).len() as u32;
    let (first, _) = render_with(&path, ch, "small");
    assert_eq!(first.calls(), n);

    // 档位没变：什么都不标
    let p = Project::open(&path).unwrap();
    assert_eq!(p.mark_stale_unless_profile("small").unwrap(), 0);
    // 换到 large：全部就绪句过时，重新排队后真的再调用引擎
    assert_eq!(p.mark_stale_unless_profile("large").unwrap(), n);
    drop(p);
    let (second, rec) = render_with(&path, ch, "large");
    assert_eq!(second.calls(), n, "换档位后应重新合成，不命中旧缓存");
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::SegmentReady { cached: true, .. })),
        0
    );
    let seg = common::segments(&path, ch)[1].clone();
    assert_eq!(seg.status, SegmentStatus::Ready);
    // 句子上存实际返回的模型（服务回退到别的模型时与档位不同）和合成时的档位
    assert_eq!(
        model_columns(&path, seg.id),
        (Some("fake-small".into()), Some("large".into()))
    );
    // 再标一次 large 不会循环重做
    assert_eq!(
        Project::open(&path)
            .unwrap()
            .mark_stale_unless_profile("large")
            .unwrap(),
        0
    );
}

/// 改字后换档位，再撤销：恢复出的旧成品按它自己的档位复核，保持就绪；要不要换档重做，
/// 由调用方启动渲染器前的 `mark_stale_unless_profile` 决定（App 每次启动前都做，选了保留时跳过）。
#[test]
fn undo_restored_audio_follows_the_explicit_profile_step() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    render_with(&path, ch, "small");
    let seg = common::segments(&path, ch)[1].clone();
    let p = Project::open(&path).unwrap();
    p.set_spoken_text(seg.id, "改过的字。").unwrap();
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    drop(p);
    // 档位没变：复核通过
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = Renderer::start(&path, engine.clone(), rec.clone(), with_profile("small")).unwrap();
    common::shutdown(r);
    assert_eq!(common::segments(&path, ch)[1].status, SegmentStatus::Ready);

    let p = Project::open(&path).unwrap();
    p.replay_edit(p.edit_revision().unwrap(), true).unwrap();
    p.mark_stale_unless_profile("large").unwrap();
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    // 保留成品：直接启动，恢复的旧档位音频仍可用
    let paused = RendererConfig {
        start_paused: true,
        ..with_profile("large")
    };
    let engine = Arc::new(FakeEngine::new(1));
    let r = Renderer::start(&path, engine, Arc::new(Recorder::default()), paused).unwrap();
    common::shutdown(r);
    assert_eq!(p.segment(seg.id).unwrap().status, SegmentStatus::Ready);
    // 不保留：启动前按档位标过时，真的重做
    assert!(p.mark_stale_unless_profile("large").unwrap() > 0);
    drop(p);
    let (second, _) = render_with(&path, ch, "large");
    assert!(second.texts().iter().any(|t| t == &seg.text_spoken));
    assert_eq!(
        model_columns(&path, seg.id).1.as_deref(),
        Some("large"),
        "撤销恢复的旧档位音频应按当前档位重做"
    );
}

/// 渲染器运行中别处做了撤销：聚焦章时就按现在的配置复核恢复出的就绪，不等下次重启。
#[test]
fn running_renderer_rechecks_restored_audio_on_focus() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    render_with(&path, ch, "small");
    let seg = common::segments(&path, ch)[1].clone();
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = Renderer::start(&path, engine.clone(), rec.clone(), with_profile("small")).unwrap();
    // 运行中：改字 → 换一版（不进历史）→ 撤销，恢复出上一版的就绪
    let p = Project::open(&path).unwrap();
    let old = p.candidate(seg.id).unwrap().render_key;
    p.set_spoken_text(seg.id, "改过的字。").unwrap();
    p.bump_nonce(seg.id).unwrap();
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    assert_eq!(p.segment(seg.id).unwrap().status, SegmentStatus::Ready);
    r.focus_chapter(Some(ch));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while p
        .candidate(seg.id)
        .is_ok_and(|c| c.status != SegmentStatus::Ready || c.render_key == old)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "运行中的渲染器应复核撤销恢复的上一版音频并重做"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    common::shutdown(r);
}
