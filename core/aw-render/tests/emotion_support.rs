// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 设计 §11-8：引擎说这个声音不支持情绪时，渲染不传情绪指令和情绪参数。

mod common;

use std::sync::Arc;

use aw_project::{AgeGroup, Emotion, Gender, NarrationMode, Project, SegmentKind};
use aw_render::{Renderer, Synth, SynthAudio, SynthError, SynthRequest};
use common::{FakeEngine, Recorder};

/// 包一层假引擎：除了 `ok` 这个声音，都说不支持情绪。
struct Picky {
    inner: Arc<FakeEngine>,
    ok: &'static str,
}

#[async_trait::async_trait]
impl Synth for Picky {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        self.inner.synthesize(req).await
    }

    fn supports_emotion(&self, voice_id: &str) -> bool {
        voice_id == self.ok
    }
}

fn requests_for(voice: &str) -> Vec<SynthRequest> {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project_from(
        dir.path(),
        "第1章 标题\n\u{3000}\u{3000}他说：“你给我出去！”\n",
    );
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    let d = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    let he = p
        .add_character("张三", Gender::Male, AgeGroup::Adult)
        .unwrap();
    p.set_segment_speaker(d.id, he).unwrap();
    p.set_segment_emotion(d.id, Emotion::Angry, 0.9).unwrap();
    p.set_character_voice(he, Some(voice)).unwrap();
    drop(p);
    let inner = Arc::new(FakeEngine::new(1));
    let engine = Arc::new(Picky {
        inner: inner.clone(),
        ok: "qwen3:ryan",
    });
    let rec = Arc::new(Recorder::default());
    let r = Renderer::start(&path, engine, rec.clone(), common::config(2)).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let reqs = inner.requests.lock().unwrap().clone();
    let manifest = Project::open(&path)
        .unwrap()
        .render_manifest(d.id)
        .unwrap()
        .unwrap();
    let matching: Vec<_> = reqs.into_iter().filter(|q| q.voice_id == voice).collect();
    assert_eq!(manifest.style, matching[0].instruct);
    matching
}

#[test]
fn unsupported_voice_gets_no_emotion() {
    let reqs = requests_for("qwen3:aiden");
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].instruct.is_none() && reqs[0].emotion.is_none());
}

#[test]
fn supported_voice_keeps_emotion() {
    let reqs = requests_for("qwen3:ryan");
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].emotion, Some(Emotion::Angry));
    assert!(reqs[0].instruct.is_some());
}
