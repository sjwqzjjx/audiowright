// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 朗读模式（设计 §10.3）：单人模式全书用书的默认声音（单句换声音仍优先）、不带情绪；
//! 多人模式按角色声音和情绪合成。费用估算也按模式。

mod common;

use std::sync::Arc;

use aw_project::{AgeGroup, Emotion, Gender, NarrationMode, Project, SegmentKind};
use aw_render::{EstimateOptions, estimate_cloud_cost};
use common::{FakeEngine, Recorder};

const TEXT: &str = "第1章 标题\n\u{3000}\u{3000}他说：“你给我出去！”\n\u{3000}\u{3000}夜深了。\n";

/// 一章：台词归张三（声音 ryan、生气），返回项目路径、章 id、台词句文本。
fn cast_book(dir: &std::path::Path, voice: &str) -> (std::path::PathBuf, i64, String) {
    let path = common::make_project_from(dir, TEXT);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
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
    (path, ch, d.text_spoken)
}

fn render(path: &std::path::Path, ch: i64) -> Vec<aw_render::SynthRequest> {
    let engine = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = common::start(path, &engine, &rec, 2);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    engine.requests.lock().unwrap().clone()
}

#[test]
fn single_mode_uses_book_voice_without_emotion() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch, line) = cast_book(dir.path(), "qwen3:ryan");
    Project::open(&path)
        .unwrap()
        .set_narration_mode(NarrationMode::Single)
        .unwrap();
    let reqs = render(&path, ch);
    let d = reqs.iter().find(|q| q.text == line).unwrap();
    assert_eq!(d.voice_id, common::VOICE);
    assert!(d.instruct.is_none() && d.emotion.is_none());
}

#[test]
fn single_mode_keeps_segment_voice_override() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch, line) = cast_book(dir.path(), "qwen3:ryan");
    let p = Project::open(&path).unwrap();
    let d = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    p.set_segment_voice_override(d.id, Some("qwen3:aiden"))
        .unwrap();
    drop(p);
    let reqs = render(&path, ch);
    assert_eq!(
        reqs.iter().find(|q| q.text == line).unwrap().voice_id,
        "qwen3:aiden"
    );
}

#[test]
fn multi_mode_uses_character_voice_and_emotion() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch, line) = cast_book(dir.path(), "qwen3:ryan");
    Project::open(&path)
        .unwrap()
        .set_narration_mode(NarrationMode::Multi)
        .unwrap();
    let reqs = render(&path, ch);
    let d = reqs.iter().find(|q| q.text == line).unwrap();
    assert_eq!(d.voice_id, "qwen3:ryan");
    assert_eq!(d.emotion, Some(Emotion::Angry));
    assert!(d.instruct.is_some());
}

#[test]
fn estimate_follows_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _, _) = cast_book(dir.path(), "volc:BV001_streaming");
    let p = Project::open(&path).unwrap();
    let opts = EstimateOptions {
        voice_id_default: common::VOICE.into(),
        price_micro_per_10k_chars: 5_000_000,
    };
    p.set_narration_mode(NarrationMode::Single).unwrap();
    assert_eq!(estimate_cloud_cost(&p, &opts).unwrap().segments, 0);
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    assert_eq!(estimate_cloud_cost(&p, &opts).unwrap().segments, 1);
}
