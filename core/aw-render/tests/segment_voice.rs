// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 单句实际声音的查询：和真实调度送给引擎的声音、实际扣费逐句对照。

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aw_project::{AgeGroup, Gender, NarrationMode, Project, SegmentKind};
use aw_render::{
    CloudOptions, EstimateOptions, RenderEvent, Renderer, SegmentVoice, Synth, billable_chars,
    cloud_cost_micro, segment_voice,
};
use common::{FakeEngine, Recorder};

const PRICE: u64 = 12_345;
const TEXT: &str = "第1章 标题\n\u{3000}\u{3000}张三说：“你给我出去！”\n\u{3000}\u{3000}李四说：“我偏不走。”\n\
    \u{3000}\u{3000}王五说：“都别吵了。”\n\u{3000}\u{3000}夜深了。\n\u{3000}\u{3000}外面下着雨。\n";

fn opts() -> EstimateOptions {
    EstimateOptions {
        voice_id_default: common::VOICE.into(),
        price_micro_per_10k_chars: PRICE,
    }
}

/// 张三用云端声音，李四没分配声音，王五有云端声音但这句换成本机，最后一句旁白单独换成云端。
/// 旁白角色自己也有声音。
fn book(dir: &Path, mode: NarrationMode, default: Option<&str>) -> (PathBuf, i64) {
    let path = common::make_project_from(dir, TEXT);
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    p.set_narration_mode(mode).unwrap();
    p.set_default_voice_id(default).unwrap();
    let narrator = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.is_narrator)
        .unwrap();
    p.set_character_voice(narrator.id, Some("volc:narrator"))
        .unwrap();
    let all = p.segments(ch, 0, 100).unwrap();
    let mut lines = all.iter().filter(|s| s.kind == SegmentKind::Dialogue);
    let cast = [
        ("张三", Some("volc:zhang")),
        ("李四", None),
        ("王五", Some("volc:wang")),
    ];
    for (s, (name, voice)) in lines.clone().zip(cast) {
        let id = p
            .add_character(name, Gender::Male, AgeGroup::Adult)
            .unwrap();
        p.set_segment_speaker(s.id, id).unwrap();
        p.set_character_voice(id, voice).unwrap();
    }
    assert_eq!(lines.clone().count(), 3);
    p.set_segment_voice_override(lines.next_back().unwrap().id, Some("qwen3:ryan"))
        .unwrap();
    p.set_segment_voice_override(all.last().unwrap().id, Some("volc:rain"))
        .unwrap();
    (path, ch)
}

fn answers(path: &Path, ch: i64) -> BTreeMap<String, SegmentVoice> {
    let p = Project::open(path).unwrap();
    p.segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind != SegmentKind::Pause)
        .map(|s| {
            let v = segment_voice(&p, s.id, &opts()).unwrap();
            (s.text_spoken, v)
        })
        .collect()
}

fn start(
    path: &Path,
    local: &Arc<FakeEngine>,
    cloud: &Arc<FakeEngine>,
) -> (Renderer, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let options = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    let r =
        Renderer::start_with_cloud(path, local.clone(), options, rec.clone(), common::config(1))
            .unwrap();
    (r, rec)
}

fn voices(engine: &FakeEngine) -> Vec<(String, String)> {
    let requests = engine.requests.lock().unwrap();
    requests
        .iter()
        .map(|q| (q.text.clone(), q.voice_id.clone()))
        .collect()
}

#[test]
fn matches_what_the_scheduler_sends_in_every_mode() {
    let modes = [NarrationMode::Multi, NarrationMode::Single];
    let defaults = [None, Some("volc:book"), Some("qwen3:serena")];
    for (mode, default) in modes.into_iter().flat_map(|m| defaults.map(|d| (m, d))) {
        let dir = tempfile::tempdir().unwrap();
        let (path, ch) = book(dir.path(), mode, default);
        let before = answers(&path, ch);
        let (local, cloud) = (Arc::new(FakeEngine::new(1)), Arc::new(FakeEngine::new(1)));
        let (r, rec) = start(&path, &local, &cloud);
        r.enqueue_chapter(ch).unwrap();
        rec.wait_chapter(ch);
        common::shutdown(r);

        let mut sent: BTreeMap<String, (String, bool)> = BTreeMap::new();
        for (engine, is_cloud) in [(&local, false), (&cloud, true)] {
            for (text, voice) in voices(engine) {
                sent.insert(text, (voice, is_cloud));
            }
        }
        let told: BTreeMap<_, _> = before
            .iter()
            .map(|(t, v)| (t.clone(), (v.voice_id.clone(), v.cloud)))
            .collect();
        assert_eq!(told, sent, "{mode:?} 默认声音 {default:?}");

        let spent = Project::open(&path).unwrap().cloud_spend().unwrap();
        let cost: u64 = before.values().map(|v| v.cost_micro).sum();
        assert_eq!(cost, spent.spent_micro, "费用要和实际入账一致");
        for (text, v) in &before {
            let chars = if v.cloud { billable_chars(text) } else { 0 };
            assert_eq!(v.billed_chars, chars);
            assert_eq!(v.cost_micro, cloud_cost_micro(chars, PRICE));
        }
        assert_eq!(answers(&path, ch), before, "就绪后重新合成仍要给出费用");
    }
}

#[test]
fn regenerating_a_ready_cloud_line_costs_exactly_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch) = book(dir.path(), NarrationMode::Multi, None);
    let (local, cloud) = (Arc::new(FakeEngine::new(1)), Arc::new(FakeEngine::new(1)));
    let (r, rec) = start(&path, &local, &cloud);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    let p = Project::open(&path).unwrap();
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    let quote = segment_voice(&p, id, &opts()).unwrap();
    assert!(quote.cloud && quote.cost_micro > 0);
    let before = p.cloud_spend().unwrap().spent_micro;
    rec.clear();
    r.regenerate(id).unwrap();
    rec.wait("重新合成", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::SegmentReady { segment_id, .. } if *segment_id == id))
    });
    common::shutdown(r);
    let after = p.cloud_spend().unwrap().spent_micro;
    assert_eq!(after - before, quote.cost_micro);
}

#[test]
fn blank_lines_are_never_billed_and_missing_lines_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ch) = book(dir.path(), NarrationMode::Multi, None);
    let p = Project::open(&path).unwrap();
    let id = p.segments(ch, 0, 100).unwrap().last().unwrap().id;
    p.set_spoken_text(id, "  ").unwrap();
    let v = segment_voice(&p, id, &opts()).unwrap();
    assert_eq!((v.cloud, v.billed_chars, v.cost_micro), (false, 0, 0));
    assert!(segment_voice(&p, -1, &opts()).is_err());
}
