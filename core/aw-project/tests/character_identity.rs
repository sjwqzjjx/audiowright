// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色全书改名与合并：改名不动句子，合并连锁定句一起归过去，两者都能撤销。

mod common;

use aw_project::{
    AgeGroup, CharacterInfo, Gender, NarrationMode, Project, ReadyInfo, SegmentInfo, SegmentKind,
    SegmentStatus, VoiceSwitch,
};

const BOOK: &str =
    "第一章 开始\n　　他说：“走吧。”\n　　他又说：“等等。”\n第二章 结束\n　　他说：“回家。”\n";

fn dialogue(p: &Project) -> Vec<SegmentInfo> {
    p.chapters()
        .unwrap()
        .iter()
        .flat_map(|c| p.segments(c.id, 0, 100).unwrap())
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect()
}

fn find(p: &Project, id: i64) -> CharacterInfo {
    p.characters()
        .unwrap()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
}

/// 三句台词分在两章，都归“陈令”：第一句锁定，另两句不锁定。另有一个“陈伶”。
fn fixture(dir: &std::path::Path) -> (Project, i64, i64) {
    let (path, _) = common::create(dir, BOOK);
    let p = Project::open(&path).unwrap();
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    let wrong = p
        .add_character("陈令", Gender::Male, AgeGroup::Young)
        .unwrap();
    let right = p
        .add_character("陈伶", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    for (i, s) in dialogue(&p).iter().enumerate() {
        p.set_segment_speaker(s.id, wrong).unwrap();
        p.set_edit_locks(s.id, i == 0, false).unwrap();
        let rev = p.candidate(s.id).unwrap().rev;
        let info = ReadyInfo {
            render_key: Some(format!("key-{i}")),
            model_profile: Some("small".into()),
            model_id: Some("small".into()),
            duration_ms: 100,
        };
        assert!(p.mark_ready(s.id, rev, &info).unwrap());
    }
    (p, wrong, right)
}

fn undo(p: &Project) {
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
}

#[test]
fn rename_covers_the_whole_book_without_touching_lines() {
    let dir = tempfile::tempdir().unwrap();
    let (p, wrong, _) = fixture(dir.path());
    let before = dialogue(&p);
    p.rename_character(wrong, " 陈玲 ").unwrap();
    let c = find(&p, wrong);
    assert_eq!(
        (c.name.as_str(), c.aliases.as_slice()),
        ("陈玲", &["陈令".to_owned()][..])
    );
    assert_eq!(dialogue(&p), before, "改名不能改动或作废任何句子");

    // 改回来：主名不能同时留在别名里
    p.rename_character(wrong, "陈令").unwrap();
    assert_eq!(find(&p, wrong).aliases, ["陈玲"]);
    undo(&p);
    undo(&p);
    let c = find(&p, wrong);
    assert_eq!((c.name.as_str(), c.aliases.len()), ("陈令", 0));
    assert_eq!(dialogue(&p), before);
}

#[test]
fn narrator_and_unfinished_casting_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (p, wrong, right) = fixture(dir.path());
    assert!(p.rename_character(wrong, "  ").is_err());
    assert!(p.rename_character(-1, "甲").is_err());
    let merge = |from, into| p.preview_voice_switch(VoiceSwitch::Merge { from, into }, "local");
    assert!(merge(wrong, wrong).is_err());
    assert!(merge(wrong, -1).is_err());
    if let Some(n) = p.characters().unwrap().into_iter().find(|c| c.is_narrator) {
        assert!(p.rename_character(n.id, "甲").is_err());
        assert!(merge(n.id, right).is_err());
        assert!(merge(wrong, n.id).is_err());
    }
    p.create_casting_job("fake", "{}").unwrap();
    assert!(p.rename_character(wrong, "甲").is_err());
    assert!(merge(wrong, right).is_err());
    assert_eq!(find(&p, wrong).name, "陈令");
}

#[test]
fn merge_moves_locked_lines_and_undo_restores_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (p, wrong, right) = fixture(dir.path());
    p.set_character_voice(right, Some("qwen3:ryan")).unwrap();
    p.change_reading(Some(wrong), "回家", Some("回 家"), false, None)
        .unwrap();
    let (before, people) = (dialogue(&p), p.characters().unwrap());
    let rules = p.reading_rules().unwrap().len();

    let plan = p
        .preview_voice_switch(
            VoiceSwitch::Merge {
                from: wrong,
                into: right,
            },
            "local",
        )
        .unwrap();
    assert_eq!(plan.segment_ids.len(), 3, "声音不同，三句都要重做");
    p.accept_voice_switch(&plan).unwrap();
    let after = dialogue(&p);
    assert!(after.iter().all(|s| s.character_id == Some(right)));
    assert!(after.iter().all(|s| s.status == SegmentStatus::Stale));
    let locks = |v: &[SegmentInfo]| v.iter().map(|s| s.speaker_locked).collect::<Vec<_>>();
    assert_eq!(locks(&after), locks(&before), "合并不改变锁定状态");
    assert_eq!(after[2].text_spoken, after[2].text_raw, "改用新角色的读法");
    let c = find(&p, right);
    assert_eq!((c.name.as_str(), c.line_count), ("陈伶", 3));
    assert_eq!(c.aliases, ["陈令"]);
    assert_eq!(
        (c.gender, c.age),
        (Gender::Male, AgeGroup::Young),
        "补上未知的"
    );
    assert!(!p.characters().unwrap().iter().any(|c| c.id == wrong));

    undo(&p);
    assert_eq!(p.characters().unwrap(), people);
    assert_eq!(p.reading_rules().unwrap().len(), rules);
    let restored = dialogue(&p);
    for (a, b) in restored.iter().zip(&before) {
        assert_eq!(
            (a.character_id, a.speaker_locked, &a.text_spoken, a.status),
            (b.character_id, b.speaker_locked, &b.text_spoken, b.status)
        );
    }
    p.replay_edit(p.edit_revision().unwrap(), true).unwrap();
    assert!(dialogue(&p).iter().all(|s| s.character_id == Some(right)));
}

/// 两个角色声音相同：只换归属，成品留着；没有台词的角色也能合并。
#[test]
fn merge_with_same_voice_keeps_audio() {
    let dir = tempfile::tempdir().unwrap();
    let (p, wrong, right) = fixture(dir.path());
    let plan = p
        .preview_voice_switch(
            VoiceSwitch::Merge {
                from: wrong,
                into: right,
            },
            "local",
        )
        .unwrap();
    assert!(plan.changed && plan.segment_ids.is_empty());
    p.accept_voice_switch(&plan).unwrap();
    assert!(
        dialogue(&p)
            .iter()
            .all(|s| s.status == SegmentStatus::Ready && s.character_id == Some(right))
    );

    let empty = p
        .add_character("空", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    let plan = p
        .preview_voice_switch(
            VoiceSwitch::Merge {
                from: empty,
                into: right,
            },
            "local",
        )
        .unwrap();
    assert!(plan.changed);
    p.accept_voice_switch(&plan).unwrap();
    assert_eq!(find(&p, right).aliases, ["陈令", "空"]);
}
