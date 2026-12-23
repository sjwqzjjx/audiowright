// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 缓存键的固定值。改动调度、声音解析时，同一输入算出的键必须逐位不变，
//! 否则旧成品会无故重算，云端句会重复计费。真要改键就升 KEY_VERSION 并更新这里。

mod common;

use std::path::Path;
use std::sync::Arc;

use aw_project::{AgeGroup, Emotion, Gender, NarrationMode, Project, SegmentKind};
use aw_render::{CloudOptions, Renderer, Synth};
use common::{FakeEngine, Recorder};

const TEXT: &str = "第1章 标题\n\u{3000}\u{3000}甲说：“你给我出去！”\n\u{3000}\u{3000}乙说：“我偏不走。”\n\
    \u{3000}\u{3000}夜深了。\n\u{3000}\u{3000}The rain kept falling all night.\n";

/// 甲：云端、生气；乙：本机预设、生气；倒数第二句旁白换成克隆声音；种子固定。
fn keys(dir: &Path, mode: NarrationMode) -> Vec<(String, String)> {
    let path = common::make_project_from(dir, TEXT);
    let ch = common::chapter_ids(&path)[0];
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute("UPDATE book SET book_seed=42", [])
        .unwrap();
    let p = Project::open(&path).unwrap();
    p.set_narration_mode(mode).unwrap();
    p.set_default_voice_id(Some("qwen3:serena")).unwrap();
    let all = common::segments(&path, ch);
    let cast = [("甲", "volc:BV001_streaming"), ("乙", "qwen3:ryan")];
    let lines = all.iter().filter(|s| s.kind == SegmentKind::Dialogue);
    for (s, (name, voice)) in lines.zip(cast) {
        let id = p
            .add_character(name, Gender::Male, AgeGroup::Adult)
            .unwrap();
        p.set_segment_speaker(s.id, id).unwrap();
        p.set_segment_emotion(s.id, Emotion::Angry, 0.9).unwrap();
        p.set_character_voice(id, Some(voice)).unwrap();
    }
    let clone = format!(
        "clone:018df2bd-87ac-48fc-bc33-b57bf2cd5291:2:{}",
        "a".repeat(64)
    );
    p.set_segment_voice_override(all[all.len() - 2].id, Some(&clone))
        .unwrap();
    let options = CloudOptions {
        engine: Some(Arc::new(FakeEngine::new(0)) as Arc<dyn Synth>),
        ..Default::default()
    };
    let rec = Arc::new(Recorder::default());
    let local = Arc::new(FakeEngine::new(0));
    let r =
        Renderer::start_with_cloud(&path, local, options, rec.clone(), common::config(1)).unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    common::segments(&path, ch)
        .into_iter()
        .filter_map(|s| Some((s.text_spoken, p.candidate(s.id).unwrap().render_key?)))
        .collect()
}

#[test]
fn keys_are_bit_identical_to_the_released_ones() {
    let mut actual = String::new();
    for mode in [NarrationMode::Multi, NarrationMode::Single] {
        let dir = tempfile::tempdir().unwrap();
        for (text, key) in keys(dir.path(), mode) {
            actual += &format!("{mode:?} {text} {key}\n");
        }
    }
    assert_eq!(actual, include_str!("data/keys.txt"));
}
