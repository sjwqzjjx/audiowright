// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 旧工程（v13：裸模型名、v3 键、没有清单）和模型快照更新：成品不能无故作废，也不能误命中新请求。

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aw_project::{Project, SegmentStatus, VoiceSwitch, cache_file};
use aw_render::{Renderer, RendererConfig, Synth, SynthAudio, SynthError, SynthRequest};
use common::Recorder;

const HIGH: &str = "qwen3-tts-1.7b-customvoice-8bit";
const LOW: &str = "qwen3-tts-0.6b-customvoice-8bit";

/// 固定返回一个模型的假引擎，记下合成过的文字。
struct Engine {
    model: String,
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Synth for Engine {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        self.calls.lock().unwrap().push(req.text);
        Ok(SynthAudio {
            sample_rate: 24_000,
            model_id: self.model.clone(),
            pcm_f32le: vec![0; 960],
        })
    }
}

/// 启动、排章、等整章就绪，返回真正合成过的文字。
fn render(path: &Path, ch: i64, profile: &str, actual: &str) -> Vec<String> {
    let engine = Arc::new(Engine {
        model: actual.into(),
        calls: Mutex::default(),
    });
    let rec = Arc::new(Recorder::default());
    let config = RendererConfig {
        model_profile: profile.into(),
        ..common::config(1)
    };
    let r = Renderer::start(path, engine.clone(), rec.clone(), config).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    std::mem::take(&mut *engine.calls.lock().unwrap())
}

/// v3 键的独立实现（与发布过的 M3 一致），不复用被测代码。
fn v3_key(p: &Project, id: i64, voice: &str, profile: &str) -> String {
    let c = p.candidate(id).unwrap();
    let seed = aw_render::segment_seed(p.book_seed().unwrap(), &c.text_spoken, c.nonce);
    let mut h = blake3::Hasher::new();
    for part in [
        &3u32.to_le_bytes()[..],
        c.text_spoken.as_bytes(),
        voice.as_bytes(),
        &1u32.to_le_bytes(),
        c.lang.as_code().as_bytes(),
        &seed.to_le_bytes(),
        profile.as_bytes(),
        &[0],
        b"local",
    ] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex().to_string()
}

fn db(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path.join("project.sqlite")).unwrap()
}

fn all_stale(path: &Path) {
    db(path)
        .execute("UPDATE segment SET status='Stale', rev=rev+1", [])
        .unwrap();
}

/// 真实的 v13 工程：先正常合成，再把键、文件名和表结构都改回 v13 的样子。
fn v13_book(dir: &Path) -> (PathBuf, i64) {
    let path = common::make_project(dir, 1, 5);
    let ch = common::chapter_ids(&path)[0];
    render(&path, ch, HIGH, HIGH);
    let p = Project::open(&path).unwrap();
    let conn = db(&path);
    for s in common::segments(&path, ch) {
        let old = p.candidate(s.id).unwrap().render_key.unwrap();
        let key = v3_key(&p, s.id, common::VOICE, HIGH);
        let to = cache_file(&path, &key);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(cache_file(&path, &old), to).unwrap();
        conn.execute(
            "UPDATE segment SET render_key=?1 WHERE id=?2",
            rusqlite::params![key, s.id],
        )
        .unwrap();
    }
    drop(p);
    conn.execute_batch(
        "DROP TABLE render_manifest;
         DROP TABLE mix_event;
         ALTER TABLE edit_log DROP COLUMN settings_before;
         ALTER TABLE edit_log DROP COLUMN settings_after;
         UPDATE schema_version SET version = 13;",
    )
    .unwrap();
    (path, ch)
}

fn playable(path: &Path, ch: i64) -> usize {
    let p = Project::open(path).unwrap();
    common::segments(path, ch)
        .iter()
        .filter(|s| {
            s.status == SegmentStatus::Ready && p.segment_audio_path(s.id).unwrap().is_some()
        })
        .count()
}

/// 换旁白声音再撤销，返回撤销后的就绪句数。
fn switch_voice_and_undo(path: &Path, ch: i64) -> usize {
    let p = Project::open(path).unwrap();
    let change = VoiceSwitch::Narrator(Some("qwen3:other".into()));
    let plan = p.preview_voice_switch(change, common::VOICE).unwrap();
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(playable(path, ch), 0);
    p.replay_edit(revision, false).unwrap();
    playable(path, ch)
}

#[test]
fn v13_book_stays_ready_with_a_resolved_or_unreadable_model_directory() {
    for target in [format!("{HIGH}@abc"), HIGH.to_owned()] {
        let dir = tempfile::tempdir().unwrap();
        let (path, ch) = v13_book(dir.path());
        let p = Project::open(&path).unwrap();
        let n = common::segments(&path, ch).len();
        assert_eq!(p.mark_stale_unless_profile(&target).unwrap(), 0);
        assert_eq!(p.outdated_count(&target).unwrap(), 0);
        assert!(render(&path, ch, &target, "不该合成").is_empty());
        assert_eq!(playable(&path, ch), n);
        // 模型真的不同才重做
        let low = target.replace("1.7b", "0.6b");
        assert_eq!(p.mark_stale_unless_profile(&low).unwrap() as usize, n);
    }
}

#[test]
fn undo_restores_v13_audio_under_a_snapshot_target() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch) = v13_book(dir.path());
    let n = common::segments(&path, ch).len();
    assert_eq!(switch_voice_and_undo(&path, ch), n);
    assert!(render(&path, ch, &format!("{HIGH}@abc"), "不该合成").is_empty());
    assert_eq!(playable(&path, ch), n);
}

/// 旧键没有快照，不能当成新请求的成品；只重做真正过时的那一句。
#[test]
fn a_new_request_never_hits_the_v13_file() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch) = v13_book(dir.path());
    let line = common::segments(&path, ch)[2].clone();
    let p = Project::open(&path).unwrap();
    p.set_spoken_text(line.id, "临时改一下。").unwrap();
    p.set_spoken_text(line.id, &line.text_spoken).unwrap();
    let target = format!("{HIGH}@abc");
    assert_eq!(render(&path, ch, &target, &target), [line.text_spoken]);
}

#[test]
fn updated_snapshot_keeps_audio_until_the_user_asks() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 5);
    let ch = common::chapter_ids(&path)[0];
    let (old, new) = (format!("{HIGH}@a"), format!("{HIGH}@b"));
    let n = render(&path, ch, &old, &old).len();
    let p = Project::open(&path).unwrap();
    assert_eq!(p.mark_stale_unless_profile(&new).unwrap(), 0);
    assert_eq!(p.outdated_count(&new).unwrap() as usize, n);
    // 保留旧成品后换声音再撤销，仍按成品自己的快照复核
    assert_eq!(switch_voice_and_undo(&path, ch), n);
    assert!(render(&path, ch, &new, "不该合成").is_empty());
    // 用户选择重做：可预览、可撤销
    let plan = p
        .preview_voice_switch(VoiceSwitch::Model(new.clone()), common::VOICE)
        .unwrap();
    assert_eq!(plan.segment_ids.len(), n);
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(render(&path, ch, &new, &new).len(), n);
    assert_eq!(p.outdated_count(&new).unwrap(), 0);
    p.replay_edit(revision, false).unwrap();
    assert!(render(&path, ch, &new, "不该合成").is_empty());
    assert_eq!(p.outdated_count(&new).unwrap() as usize, n);
}

#[test]
fn kept_audio_of_another_model_survives_voice_undo() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 5);
    let ch = common::chapter_ids(&path)[0];
    let old = format!("{HIGH}@a");
    let n = render(&path, ch, &old, &old).len();
    assert_eq!(switch_voice_and_undo(&path, ch), n);
    // 保留成品时调用方不标过时，直接按新档位启动
    assert!(render(&path, ch, &format!("{LOW}@a"), "不该合成").is_empty());
}

/// 缺高档模型的机器上 A→B→A：引擎再次确认回落后，其余句子复用当时的低档成品。
#[test]
fn confirmed_fallback_reuses_existing_low_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 5);
    let ch = common::chapter_ids(&path)[0];
    let (high, low) = (format!("{HIGH}@a"), format!("{LOW}@a"));
    let n = render(&path, ch, &high, &low).len();
    let p = Project::open(&path).unwrap();
    for (voice, calls) in [("qwen3:other", n), (common::VOICE, 1)] {
        p.set_default_voice_id(Some(voice)).unwrap();
        all_stale(&path);
        assert_eq!(render(&path, ch, &high, &low).len(), calls, "{voice}");
    }
    // 高档模型装好后，新会话先问引擎，得到高档成品就不再用低档的
    all_stale(&path);
    assert_eq!(render(&path, ch, &high, &high).len(), n);
    assert_eq!(p.degraded_count(&high).unwrap(), 0);
}

/// 目标模型在同一会话里恢复后，不能再拿以前的低档成品充数。
#[test]
fn recovered_target_model_stops_reusing_low_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 5);
    let ch = common::chapter_ids(&path)[0];
    let (high, low) = (format!("{HIGH}@a"), format!("{LOW}@a"));
    let n = render(&path, ch, &high, &low).len();
    all_stale(&path);
    let engine = Arc::new(Recovering {
        low,
        high: high.clone(),
        calls: Mutex::default(),
    });
    let rec = Arc::new(Recorder::default());
    let config = RendererConfig {
        model_profile: high.clone(),
        start_paused: true,
        ..common::config(1)
    };
    let r = Renderer::start(&path, engine.clone(), rec.clone(), config).unwrap();
    let ids: Vec<i64> = common::segments(&path, ch).iter().map(|s| s.id).collect();
    // 换一版的种子不同，两句都真的去问引擎：先回落，再恢复
    r.regenerate(ids[1]).unwrap();
    r.regenerate(ids[0]).unwrap();
    r.enqueue_chapter(ch).unwrap();
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(
        engine.calls.lock().unwrap().len(),
        n,
        "恢复后其余句子要用目标模型重做"
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(
        p.degraded_ids(&high).unwrap(),
        [ids[0]],
        "只有恢复前那句是低档"
    );
}

/// 第一句回落，之后目标模型可用。
struct Recovering {
    low: String,
    high: String,
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Synth for Recovering {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError> {
        let mut calls = self.calls.lock().unwrap();
        calls.push(req.text);
        let model = if calls.len() == 1 {
            &self.low
        } else {
            &self.high
        };
        Ok(SynthAudio {
            sample_rate: 24_000,
            model_id: model.clone(),
            pcm_f32le: vec![0; 960],
        })
    }
}
