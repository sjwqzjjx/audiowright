// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 写接口：改文字、人工覆盖朗读文本、词典、朗读开关。

mod common;

use aw_project::{Project, ProjectError, SegmentKind, SegmentStatus};
use common::{SAMPLE, create};

fn open(dir: &std::path::Path) -> Project {
    let (dest, _) = create(dir, SAMPLE);
    Project::open(&dest).expect("打开")
}

fn chapter(p: &Project, i: usize) -> i64 {
    p.chapters().expect("章")[i].id
}

#[test]
fn update_splits_and_renumbers() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 1);
    let before = p.segments(ch, 0, 100).expect("句子");
    let target = &before[1];
    let new = p
        .update_segment_text(target.id, "第一句。第二句！“第三句。”")
        .expect("改文字");
    assert_eq!(new.len(), 3);
    let after = p.segments(ch, 0, 100).expect("句子");
    assert_eq!(after.len(), before.len() + 2);
    assert_eq!(
        after.iter().map(|s| s.idx).collect::<Vec<_>>(),
        (0..after.len() as u32).collect::<Vec<_>>()
    );
    assert_eq!(after[1].text_raw, "第一句。");
    assert_eq!(after[3].kind, SegmentKind::Dialogue);
    assert!(
        after[1..4]
            .iter()
            .all(|s| s.para_idx == target.para_idx && s.status == SegmentStatus::Stale)
    );
    assert_eq!(after[4].text_raw, before[2].text_raw);
    assert_eq!(after[4].status, SegmentStatus::Pending);
}

#[test]
fn update_single_keeps_kind_and_normalizes() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 1);
    let dialogue = p
        .segments(ch, 0, 100)
        .expect("句子")
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .expect("对话");
    let new = p
        .update_segment_text(dialogue.id, "快走，3个人")
        .expect("改文字");
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].kind, SegmentKind::Dialogue);
    assert_eq!(new[0].text_spoken, "快走，三个人");
    assert!(matches!(
        p.update_segment_text(dialogue.id, "   "),
        Err(ProjectError::Invalid(_))
    ));
}

#[test]
fn set_spoken_override_survives_lexicon() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 3);
    let seg = p.segments(ch, 1, 1).expect("句子").remove(0);
    p.set_spoken_text(seg.id, "人工读法").expect("覆盖");
    let got = p.segment(seg.id).expect("句子");
    assert!(got.spoken_override);
    assert_eq!(
        (got.text_spoken.as_str(), got.status),
        ("人工读法", SegmentStatus::Stale)
    );
    let affected = p.lexicon_add("正文", "zhèng wén").expect("加词");
    assert_eq!(p.segment(seg.id).expect("句子").text_spoken, "人工读法");
    assert_eq!(affected, 1, "只有第二章那句；人工覆盖的第三章那句不算");
}

#[test]
fn lexicon_recomputes_only_non_override() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 2);
    let seg = p.segments(ch, 1, 1).expect("句子").remove(0);
    assert_eq!(seg.text_raw, "第二章正文。");
    let n = p.lexicon_add("正文", "内容").expect("加词");
    assert_eq!(n, 2);
    let got = p.segment(seg.id).expect("句子");
    assert_eq!(
        (got.text_spoken.as_str(), got.status),
        ("第二章内容。", SegmentStatus::Stale)
    );
    let entries = p.lexicon_list().expect("词典");
    assert_eq!(entries.len(), 1);
    let n = p
        .lexicon_update(entries[0].id, "正文", "正本")
        .expect("改词");
    assert_eq!(n, 2);
    assert_eq!(p.segment(seg.id).expect("句子").text_spoken, "第二章正本。");
    let n = p.lexicon_remove(entries[0].id).expect("删词");
    assert_eq!(n, 2);
    assert_eq!(p.segment(seg.id).expect("句子").text_spoken, "第二章正文。");
    assert!(p.lexicon_list().expect("词典").is_empty());
    assert!(matches!(
        p.lexicon_add("  ", "x"),
        Err(ProjectError::Invalid(_))
    ));
    p.lexicon_add("甲", "jiǎ").expect("加词");
    assert!(matches!(
        p.lexicon_add("甲", "y"),
        Err(ProjectError::Invalid(_))
    ));
}

#[test]
fn chapter_narrate_and_stats() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 0);
    p.set_chapter_narrate(ch, true).expect("勾选朗读");
    assert!(p.chapters().expect("章")[0].narrate);
    assert!(matches!(
        p.set_chapter_narrate(999_999, true),
        Err(ProjectError::Invalid(_))
    ));
    let ch2 = chapter(&p, 2);
    let before = p.chapters().expect("章")[2].char_count;
    let seg = p.segments(ch2, 1, 1).expect("句子").remove(0);
    p.update_segment_text(seg.id, "第二章正文加长了。")
        .expect("改文字");
    assert_eq!(p.chapters().expect("章")[2].char_count, before + 3);
}

#[test]
fn writes_mark_stale_only_affected() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 3);
    let segs = p.segments(ch, 0, 100).expect("句子");
    p.set_spoken_text(segs[1].id, "x").expect("覆盖");
    let after = p.segments(ch, 0, 100).expect("句子");
    assert_eq!(after[0].status, SegmentStatus::Pending);
    assert_eq!(after[1].status, SegmentStatus::Stale);
}

#[test]
fn editing_pause_segment_gets_proper_kind() {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = open(dir.path());
    let ch = chapter(&p, 1);
    let target = p.segments(ch, 1, 1).expect("句子")[0].id;
    let pause = p
        .update_segment_text(target, "[pause 400ms]")
        .expect("改成停顿");
    assert_eq!(pause.len(), 1);
    assert_eq!(
        (pause[0].kind, pause[0].pause_ms),
        (SegmentKind::Pause, Some(400))
    );

    // 停顿句改成普通文字：是旁白，没有 pause_ms，有朗读文本
    let text = p
        .update_segment_text(pause[0].id, "一句普通的话。")
        .expect("停顿改文字");
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].kind, SegmentKind::Narration);
    assert_eq!(text[0].pause_ms, None);
    assert!(!text[0].text_spoken.is_empty());

    // 停顿句改成另一个时长的停顿
    let again = p
        .update_segment_text(target_id_after(&p, ch), "[pause 600ms]")
        .expect("再改成停顿");
    let again = p
        .update_segment_text(again[0].id, "[pause 800ms]")
        .expect("停顿改停顿");
    assert_eq!(
        (again[0].kind, again[0].pause_ms),
        (SegmentKind::Pause, Some(800))
    );
}

/// 本章第 1 句的 id（改过文字后 id 会变）。
fn target_id_after(p: &Project, ch: i64) -> i64 {
    p.segments(ch, 1, 1).expect("句子")[0].id
}
