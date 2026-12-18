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
