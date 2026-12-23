// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 请求档位和成品档位独立，只有用户要求升级时才重排降级句。

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use aw_project::Project;
use aw_render::{Renderer, Synth, SynthAudio, SynthError, SynthRequest};
use common::Recorder;

const BASE_HIGH: &str = "qwen3-tts-1.7b-base-8bit";
const BASE_LOW: &str = "qwen3-tts-0.6b-base-8bit";
const HIGH: &str = "qwen3-tts-1.7b-customvoice-8bit";
const LOW: &str = "qwen3-tts-0.6b-customvoice-8bit";

#[derive(Default)]
struct Engine {
    fallback: Option<String>,
    snapshot: Option<String>,
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Synth for Engine {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        let degraded = self.fallback.as_ref() == Some(&req.text);
        let model = match (req.voice_id.starts_with("clone:"), degraded) {
            (true, true) => BASE_LOW,
            (true, false) => BASE_HIGH,
            (false, true) => LOW,
            (false, false) => HIGH,
        };
        self.calls.lock().unwrap().push(req.text);
        Ok(SynthAudio {
            sample_rate: 24_000,
            model_id: self
                .snapshot
                .as_ref()
                .map_or_else(|| model.to_owned(), |v| format!("{model}@{v}")),
            pcm_f32le: vec![0; 960],
        })
    }
}

fn render(path: &Path, ch: i64, fallback: Option<String>) -> Vec<String> {
    render_version(path, ch, fallback, None, None)
}

fn render_version(
    path: &Path,
    ch: i64,
    fallback: Option<String>,
    target: Option<&str>,
    actual: Option<&str>,
) -> Vec<String> {
    let engine = Arc::new(Engine {
        fallback,
        snapshot: actual.map(str::to_owned),
        ..Default::default()
    });
    let rec = Arc::new(Recorder::default());
    let mut config = common::config(1);
    config.model_profile = target.map_or_else(|| HIGH.into(), |v| format!("{HIGH}@{v}"));
    config.clone_model_profile = target.map(|v| format!("{BASE_HIGH}@{v}"));
    let renderer = Renderer::start(path, engine.clone(), rec.clone(), config).unwrap();
    renderer.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(renderer);
    engine.calls.lock().unwrap().clone()
}

#[test]
fn a_fallback_wav_cannot_satisfy_a_fresh_high_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let line = common::segments(&path, ch)[1].clone();
    render(&path, ch, Some(line.text_spoken.clone()));
    let p = Project::open(&path).unwrap();
    let old = p.segment_audio_path(line.id).unwrap().unwrap();
    // 模拟重新排队，不能复用高档请求下实际生成的低档文件。
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute(
            "UPDATE segment SET status='Stale', rev=rev+1 WHERE id=?1",
            [line.id],
        )
        .unwrap();
    assert_eq!(render(&path, ch, None), [line.text_spoken]);
    assert_ne!(p.segment_audio_path(line.id).unwrap().unwrap(), old);
    assert!(old.is_file());
}

#[test]
fn cloned_voice_manifest_records_the_reference_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let line = common::segments(&path, ch)[1].clone();
    let fingerprint = "a".repeat(64);
    let voice = format!("clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:2:{fingerprint}");
    p.set_segment_voice_override(line.id, Some(&voice)).unwrap();
    render(&path, ch, None);
    let first = p.render_manifest(line.id).unwrap().unwrap();
    assert_eq!(first.voice_revision, 2);
    assert_eq!(
        first.reference_fingerprint.as_deref(),
        Some(fingerprint.as_str())
    );
    assert_eq!(first.model_profile, BASE_HIGH);
    assert_eq!(first.model_id, BASE_HIGH);
    assert_eq!(first.voice_id, voice);
    assert_eq!(first.language, "chinese");
    assert_eq!(
        first.seed,
        aw_render::segment_seed(p.book_seed().unwrap(), &line.text_spoken, 0)
    );

    // 同名、同修订但参考音或复核稿不同也不能复用。
    let changed = voice.replace(&fingerprint, &"b".repeat(64));
    let next = changed.replace(":2:", ":3:");
    let mut previous = first.render_key.clone();
    for id in [&changed, &next] {
        p.set_segment_voice_override(line.id, Some(id)).unwrap();
        assert_eq!(
            render(&path, ch, None),
            std::slice::from_ref(&line.text_spoken)
        );
        let m = p.render_manifest(line.id).unwrap().unwrap();
        assert_ne!(m.render_key, previous);
        previous = m.render_key;
    }
    // 改回第一版时，原键已经没有在用的句子，仍能找到完整的成品和实际模型。
    p.set_segment_voice_override(line.id, Some(&voice)).unwrap();
    assert!(render(&path, ch, None).is_empty());
    assert_eq!(p.render_manifest(line.id).unwrap().unwrap(), first);
}

#[test]
fn keep_and_upgrade_are_distinct_and_only_touch_degraded_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let lines = common::segments(&path, ch);
    let line = &lines[1];
    render(&path, ch, Some(line.text_spoken.clone()));
    let p = Project::open(&path).unwrap();
    let fallback = p.render_manifest(line.id).unwrap().unwrap();
    assert_eq!(fallback.model_profile, HIGH);
    assert_eq!(fallback.model_id, LOW);
    assert!(fallback.degraded());
    assert_eq!(p.mark_stale_unless_profile(HIGH).unwrap(), 0);
    assert_eq!(p.degraded_count(HIGH).unwrap(), 1);
    assert_eq!(p.degraded_ids(HIGH).unwrap(), vec![line.id]);
    assert!(p.degraded_ids(LOW).unwrap().is_empty());
    assert_eq!(p.mark_degraded_stale(LOW).unwrap(), 0);
    // 撤销时仍能验证原来的降级成品，不自动触发升级。
    p.set_spoken_text(line.id, "另一句。").unwrap();
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    let r = Renderer::start(
        &path,
        Arc::new(Engine::default()),
        Arc::new(Recorder::default()),
        aw_render::RendererConfig {
            model_profile: HIGH.into(),
            start_paused: true,
            ..common::config(1)
        },
    )
    .unwrap();
    common::shutdown(r);
    assert_eq!(p.render_manifest(line.id).unwrap(), Some(fallback));
    let other = p.candidate(lines[2].id).unwrap();
    assert_eq!(p.mark_degraded_stale(HIGH).unwrap(), 1);
    assert_eq!(p.mark_degraded_stale(HIGH).unwrap(), 0);
    assert_eq!(p.candidate(lines[2].id).unwrap(), other);
    assert_eq!(
        render(&path, ch, None),
        std::slice::from_ref(&line.text_spoken)
    );
    assert_eq!(p.degraded_count(HIGH).unwrap(), 0);
    assert_eq!(p.render_manifest(line.id).unwrap().unwrap().model_id, HIGH);
}

#[test]
fn snapshot_is_part_of_requested_and_actual_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let id = common::segments(&path, ch)[1].id;
    let mut keys = std::collections::HashSet::new();
    for (request, actual) in [("a", "b"), ("a", "c"), ("a", "a"), ("b", "b")] {
        rusqlite::Connection::open(path.join("project.sqlite"))
            .unwrap()
            .execute(
                "UPDATE segment SET status='Stale', rev=rev+1 WHERE id=?1",
                [id],
            )
            .unwrap();
        assert!(!render_version(&path, ch, None, Some(request), Some(actual)).is_empty());
        let m = p.render_manifest(id).unwrap().unwrap();
        assert_eq!(m.model_profile, format!("{HIGH}@{request}"));
        assert_eq!(m.model_id, format!("{HIGH}@{actual}"));
        assert_eq!(m.model_version(), actual);
        assert!(!m.degraded());
        assert!(keys.insert(m.render_key));
    }
}

#[test]
fn clone_and_custom_profiles_have_independent_snapshots_and_upgrades() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 2);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let line = common::segments(&path, ch)[1].clone();
    let voice = format!(
        "clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:1:{}",
        "e".repeat(64)
    );
    p.set_segment_voice_override(line.id, Some(&voice)).unwrap();
    render_version(
        &path,
        ch,
        Some(line.text_spoken.clone()),
        Some("first"),
        Some("first"),
    );
    let m = p.render_manifest(line.id).unwrap().unwrap();
    assert!(m.degraded());
    assert_eq!(m.model_profile, format!("{BASE_HIGH}@first"));
    assert_eq!(m.model_id, format!("{BASE_LOW}@first"));
    assert_eq!(
        p.mark_stale_unless_profile(&format!("{HIGH}@first"))
            .unwrap(),
        0
    );
    assert_eq!(
        p.mark_stale_unless_profile(&format!("{BASE_HIGH}@first"))
            .unwrap(),
        0
    );
    assert_eq!(p.degraded_count(HIGH).unwrap(), 0);
    assert_eq!(p.mark_degraded_stale(HIGH).unwrap(), 0);
    assert_eq!(p.degraded_count(&format!("{BASE_HIGH}@next")).unwrap(), 1);
    assert_eq!(
        p.mark_degraded_stale(&format!("{BASE_HIGH}@next")).unwrap(),
        1
    );
    assert_eq!(
        render_version(&path, ch, None, Some("next"), Some("next")),
        [line.text_spoken]
    );
    assert_eq!(p.degraded_count(BASE_HIGH).unwrap(), 0);
    // 快照变化只计数，两个系列互不影响；模型真的不同才标过时
    for (id, low, count) in [(HIGH, LOW, 2), (BASE_HIGH, BASE_LOW, 1)] {
        let target = format!("{id}@third");
        assert_eq!(p.mark_stale_unless_profile(&target).unwrap(), 0);
        assert_eq!(p.outdated_count(&target).unwrap(), count);
        assert_eq!(p.mark_stale_unless_profile(low).unwrap(), count);
    }
}

#[test]
fn incomplete_local_cache_cannot_publish_a_ready_line_without_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let line = &common::segments(&path, ch)[1];
    render(&path, ch, None);
    let p = Project::open(&path).unwrap();
    // 模拟写完文件、尚未发布清单时退出。不能把这个文件记成已知模型的成品。
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute(
        "DELETE FROM render_manifest WHERE render_key=(SELECT render_key FROM segment WHERE id=?1)",
        [line.id],
    )
    .unwrap();
    db.execute(
        "UPDATE segment SET status='Pending', render_key=NULL, model_id=NULL WHERE id=?1",
        [line.id],
    )
    .unwrap();
    assert_eq!(
        render(&path, ch, None),
        std::slice::from_ref(&line.text_spoken)
    );
    assert_eq!(p.render_manifest(line.id).unwrap().unwrap().model_id, HIGH);
}

#[test]
fn malformed_clone_is_rejected_before_synthesis() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let voice = format!(
        "clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:1:{}",
        "A".repeat(64)
    );
    p.set_default_voice_id(Some(&voice)).unwrap();
    let engine = Arc::new(Engine::default());
    let rec = Arc::new(Recorder::default());
    let r = Renderer::start(&path, engine.clone(), rec.clone(), common::config(1)).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("拒绝不合规指纹", |events| {
        events.iter().any(|event| {
            matches!(
                event,
                aw_render::RenderEvent::SegmentFailed {
                    will_retry: false,
                    ..
                }
            )
        })
    });
    common::shutdown(r);
    assert!(engine.calls.lock().unwrap().is_empty());
}
