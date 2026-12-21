// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 试听计划（设计 §11-2）、云端声音替换、角色示例台词。

mod common;

use aw_project::{AgeGroup, Gender, NarrationMode, Project, SegmentKind};

const BOOK: &str = "第一章 雨夜\n\
\u{3000}\u{3000}雨下了一夜。\n\
\u{3000}\u{3000}甲说：“你来了。”\n\
\u{3000}\u{3000}乙说：“我来了。”\n\
\u{3000}\u{3000}甲说：“坐吧。”\n\
\u{3000}\u{3000}丙说：“我也来了。”\n\
\u{3000}\u{3000}甲说：“好。”\n\
\u{3000}\u{3000}乙说：“嗯。”\n\
第二章 天明\n\
\u{3000}\u{3000}天亮了。\n\
\u{3000}\u{3000}鸟叫了。\n";

struct Book {
    _dir: tempfile::TempDir,
    p: Project,
    ch1: i64,
    ch2: i64,
    jia: i64,
    yi: i64,
}

/// 第一章台词：甲 3 句、乙 2 句、丙 1 句。
fn book() -> Book {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let chapters = p.chapters().unwrap();
    let ch1 = chapters
        .iter()
        .find(|c| c.title.contains("雨夜"))
        .unwrap()
        .id;
    let ch2 = chapters
        .iter()
        .find(|c| c.title.contains("天明"))
        .unwrap()
        .id;
    let jia = p
        .add_character("甲", Gender::Male, AgeGroup::Adult)
        .unwrap();
    let yi = p
        .add_character("乙", Gender::Female, AgeGroup::Adult)
        .unwrap();
    let bing = p
        .add_character("丙", Gender::Male, AgeGroup::Young)
        .unwrap();
    for s in p.segments(ch1, 0, 100).unwrap() {
        if s.kind != SegmentKind::Dialogue {
            continue;
        }
        let who = if s.text_raw.contains("也来") {
            bing
        } else if s.text_raw.contains("我来了") || s.text_raw.contains("嗯") {
            yi
        } else {
            jia
        };
        p.set_segment_speaker(s.id, who).unwrap();
    }
    Book {
        _dir: dir,
        p,
        ch1,
        ch2,
        jia,
        yi,
    }
}

fn texts(p: &Project, ids: &[i64]) -> Vec<String> {
    ids.iter()
        .map(|id| p.segment(*id).unwrap().text_raw)
        .collect()
}

#[test]
fn multi_plan_takes_narration_and_top_two_speakers() {
    let b = book();
    b.p.set_narration_mode(NarrationMode::Multi).unwrap();
    let plan = b.p.preview_plan().unwrap();
    let c1 = plan.iter().find(|c| c.chapter_id == b.ch1).unwrap();
    let t = texts(&b.p, &c1.segment_ids);
    assert_eq!(t.len(), 3, "{t:?}");
    assert!(t[0].contains("雨下了一夜"), "{t:?}");
    assert!(t[1].contains("你来了"), "甲第一句：{t:?}");
    assert!(t[2].contains("我来了"), "乙第一句：{t:?}");
    // 没有台词的章只有旁白
    let c2 = plan.iter().find(|c| c.chapter_id == b.ch2).unwrap();
    assert_eq!(texts(&b.p, &c2.segment_ids).len(), 1);
    // 按章序
    let order: Vec<i64> = plan.iter().map(|c| c.chapter_id).collect();
    assert!(order.iter().position(|&c| c == b.ch1) < order.iter().position(|&c| c == b.ch2));
}

#[test]
fn single_plan_takes_two_sentences() {
    let b = book();
    let plan = b.p.preview_plan().unwrap();
    let c1 = plan.iter().find(|c| c.chapter_id == b.ch1).unwrap();
    let t = texts(&b.p, &c1.segment_ids);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].contains("雨下了一夜"));
}

#[test]
fn cloud_voices_listed_and_replaced_everywhere() {
    let b = book();
    let volc = "volc:BV001_streaming";
    b.p.set_default_voice_id(Some(volc)).unwrap();
    b.p.set_character_voice(b.jia, Some("volc:BV002_streaming"))
        .unwrap();
    b.p.set_character_voice(b.yi, Some("qwen3:serena")).unwrap();
    let line = b.p.segments(b.ch2, 0, 10).unwrap()[1].id;
    b.p.set_segment_voice_override(line, Some(volc)).unwrap();
    let mut used = b.p.cloud_voices_in_use().unwrap();
    used.sort();
    assert_eq!(used, vec!["volc:BV001_streaming", "volc:BV002_streaming"]);
    b.p.replace_voice(volc, "qwen3:vivian").unwrap();
    b.p.replace_voice("volc:BV002_streaming", "qwen3:ryan")
        .unwrap();
    assert!(b.p.cloud_voices_in_use().unwrap().is_empty());
    assert_eq!(
        b.p.default_voice_id().unwrap().as_deref(),
        Some("qwen3:vivian")
    );
    assert_eq!(
        b.p.segment(line).unwrap().voice_override.as_deref(),
        Some("qwen3:vivian")
    );
    let jia =
        b.p.characters()
            .unwrap()
            .into_iter()
            .find(|c| c.id == b.jia)
            .unwrap();
    assert_eq!(jia.voice_id.as_deref(), Some("qwen3:ryan"));
}

#[test]
fn character_sample_is_first_line() {
    let b = book();
    let id = b.p.character_sample_segment(b.yi).unwrap().unwrap();
    assert!(b.p.segment(id).unwrap().text_raw.contains("我来了"));
    let nobody =
        b.p.add_character("丁", Gender::Unknown, AgeGroup::Unknown)
            .unwrap();
    assert_eq!(b.p.character_sample_segment(nobody).unwrap(), None);
}
