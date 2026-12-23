// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 切换预览和实际失效范围必须相同，手工覆盖句不能重复计费。

mod common;

use aw_project::{
    AgeGroup, Emotion, Gender, NarrationMode, Project, ReadyInfo, SegmentKind, SegmentStatus,
    SettingsStep, SwitchOutcome, VoiceSwitch,
};

const BOOK: &str = "第一章 开始\n　　他说：“走吧。”\n　　他又说：“等等。”\n　　甲。[pause 400ms]乙。\n第二章 结束\n　　回家了。\n";

fn fixture(dir: &std::path::Path) -> (Project, i64, i64, i64) {
    let (path, _) = common::create(dir, BOOK);
    let p = Project::open(&path).unwrap();
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    let role = p
        .add_character("甲", Gender::Male, AgeGroup::Adult)
        .unwrap();
    let lines: Vec<_> = p
        .segments(p.chapters().unwrap()[0].id, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    for &id in &lines {
        p.set_segment_speaker(id, role).unwrap();
    }
    p.set_segment_voice_override(lines[1], Some("volc:fixed"))
        .unwrap();
    ready(&p, lines[0], "old", "small");
    ready(&p, lines[1], "fixed", "volc");
    (p, role, lines[0], lines[1])
}

fn ready(p: &Project, id: i64, key: &str, profile: &str) {
    let rev = p.candidate(id).unwrap().rev;
    assert!(
        p.mark_ready(
            id,
            rev,
            &ReadyInfo {
                render_key: Some(key.into()),
                model_profile: Some(profile.into()),
                model_id: Some(profile.into()),
                duration_ms: 314,
            }
        )
        .unwrap()
    );
}

#[test]
fn character_switch_leaves_overridden_cloud_audio_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, fixed) = fixture(dir.path());
    let before = p.candidate(fixed).unwrap();
    let change = VoiceSwitch::Character(role, Some("volc:new".into()));
    let plan = p.preview_voice_switch(change, "local").unwrap();
    assert_eq!(plan.segment_ids, [line]);
    assert_eq!(
        plan.cloud_chars,
        [p.segment(line).unwrap().text_spoken.chars().count() as u64]
    );
    assert_eq!(p.edit_revision().unwrap(), plan.revision);
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
    p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Stale);
    let after = p.candidate(fixed).unwrap();
    assert_eq!(after.status, SegmentStatus::Ready);
    assert_eq!(after.rev, before.rev);
    assert_eq!(after.render_key, before.render_key);
}

#[test]
fn replace_is_one_undoable_edit_even_after_new_audio_and_spend() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, fixed) = fixture(dir.path());
    p.set_default_voice_id(Some("volc:fixed")).unwrap();
    p.set_character_voice(role, Some("volc:fixed")).unwrap();
    ready(&p, line, "old", "volc");
    ready(&p, fixed, "fixed", "volc");
    let chapter = p.chapters().unwrap()[1].id;
    p.set_chapter_narrate(chapter, false).unwrap();
    let plan = p
        .preview_voice_switch(
            VoiceSwitch::Replace("volc:fixed".into(), "local".into()),
            "default",
        )
        .unwrap();
    assert_eq!(plan.chapter_ids, [p.segment(line).unwrap().chapter_id]);
    assert!(plan.cloud_chars.is_empty());
    let expected: Vec<_> = p
        .segments(plan.chapter_ids[0], 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind != SegmentKind::Pause)
        .map(|s| s.id)
        .collect();
    assert_eq!(plan.segment_ids, expected);
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(revision, plan.revision + 1);
    assert!(p.cloud_voices_in_use().unwrap().is_empty());
    ready(&p, line, "new", "small");
    p.add_cloud_spent(17).unwrap();
    assert!(p.referenced_render_keys().unwrap().contains("old"));
    p.replay_edit(revision, false).unwrap();
    assert_eq!(p.default_voice_id().unwrap().as_deref(), Some("volc:fixed"));
    assert_eq!(
        p.candidate(line).unwrap().character_voice.as_deref(),
        Some("volc:fixed")
    );
    assert_eq!(
        p.candidate(fixed).unwrap().voice_override.as_deref(),
        Some("volc:fixed")
    );
    assert_eq!(
        p.candidate(line).unwrap().render_key.as_deref(),
        Some("old")
    );
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 17);
    assert!(p.accept_voice_switch(&plan).is_err());
}

#[test]
fn model_switch_only_rebuilds_other_local_profiles_and_includes_new_ready_audio() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, fixed) = fixture(dir.path());
    let change = VoiceSwitch::Model("big".into());
    let plan = p.preview_voice_switch(change.clone(), "local").unwrap();
    assert_eq!(plan.segment_ids, [line]);
    assert!(plan.cloud_chars.is_empty());
    let heading = p.segments(plan.chapter_ids[0], 0, 1).unwrap()[0].id;
    ready(&p, heading, "heading", "small");
    // 预览期间又合成好一句旧档位：换档位不花钱，接受时一并重做，不拒绝
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Stale);
    p.replay_edit(revision, false).unwrap();
    ready(&p, heading, "heading2", "big");
    let plan = p.preview_voice_switch(change, "local").unwrap();
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(fixed).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Stale);
    ready(&p, line, "new", "big");
    p.replay_edit(revision, false).unwrap();
    assert_eq!(
        p.candidate(line).unwrap().render_key.as_deref(),
        Some("old")
    );
}

#[test]
fn role_reading_changes_cost_even_with_same_override_and_undo_restores_speaker() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, _, fixed) = fixture(dir.path());
    let other = p
        .add_character("乙", Gender::Female, AgeGroup::Adult)
        .unwrap();
    p.change_reading(Some(other), "等等", Some("等一等我"), false, None)
        .unwrap();
    let before = p.segment(fixed).unwrap();
    let plan = p
        .preview_voice_switch(VoiceSwitch::Speaker(vec![fixed], other), "local")
        .unwrap();
    assert_eq!(plan.segment_ids, [fixed]);
    let revision = p.accept_voice_switch(&plan).unwrap();
    let after = p.segment(fixed).unwrap();
    assert_eq!(after.character_id, Some(other));
    assert!(
        after.text_spoken.contains("等一等我"),
        "{}",
        after.text_spoken
    );
    assert_eq!(plan.cloud_chars, [after.text_spoken.chars().count() as u64]);
    p.replay_edit(revision, false).unwrap();
    assert_eq!(p.segment(fixed).unwrap().character_id, Some(role));
    assert_eq!(p.segment(fixed).unwrap().text_spoken, before.text_spoken);
    assert_eq!(p.candidate(fixed).unwrap().status, SegmentStatus::Ready);
}

#[test]
fn reject_stale_or_invalid_assignments_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    let change = VoiceSwitch::Batch(vec![(role, Some("volc:new".into()))]);
    let plan = p.preview_voice_switch(change.clone(), "local").unwrap();
    let other = Project::open(p.path()).unwrap();
    other
        .set_chapter_narrate(plan.chapter_ids[0], false)
        .unwrap();
    assert_eq!(other.edit_revision().unwrap(), plan.revision);
    assert!(p.accept_voice_switch(&plan).is_err());
    other
        .set_chapter_narrate(plan.chapter_ids[0], true)
        .unwrap();
    let plan = p.preview_voice_switch(change.clone(), "local").unwrap();
    other.bump_nonce(line).unwrap();
    assert!(p.accept_voice_switch(&plan).is_err());
    let plan = p.preview_voice_switch(change, "local").unwrap();
    other
        .add_character("丙", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    assert!(p.accept_voice_switch(&plan).is_err());
    for assignments in [
        vec![(role, None), (role, Some("x".into()))],
        vec![(role, None), (-1, None)],
    ] {
        assert!(
            p.preview_voice_switch(VoiceSwitch::Batch(assignments), "local")
                .is_err()
        );
    }
    assert_eq!(p.candidate(line).unwrap().character_voice, None);
}

#[test]
fn no_audio_change_is_distinct_from_no_edit_and_history_overflow_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    p.set_narration_mode(NarrationMode::Single).unwrap();
    ready(&p, line, "single", "small");
    let change = VoiceSwitch::Character(role, Some("volc:silent".into()));
    let plan = p.preview_voice_switch(change.clone(), "local").unwrap();
    assert!(plan.changed && plan.segment_ids.is_empty());
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
    let same = p.preview_voice_switch(change, "local").unwrap();
    assert!(!same.changed);
    assert_eq!(p.accept_voice_switch(&same).unwrap(), revision);
    let plan = p
        .preview_voice_switch(VoiceSwitch::Narrator(Some("volc:new".into())), "local")
        .unwrap();
    aw_project::override_history_byte_limit(Some(1));
    let result = p.accept_voice_switch(&plan);
    aw_project::override_history_byte_limit(None);
    assert!(result.is_err());
    assert_eq!(p.edit_revision().unwrap(), revision);
    assert_eq!(p.default_voice_id().unwrap(), None);
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
}

#[test]
fn profiles_are_scoped_to_their_model_family_including_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, _) = fixture(dir.path());
    let heading = p.segments(p.chapters().unwrap()[0].id, 0, 1).unwrap()[0].id;
    let base = "qwen3-tts-1.7b-base-8bit";
    let custom = "qwen3-tts-1.7b-customvoice-8bit";
    ready(&p, line, "one", &format!("{base}@old"));
    ready(&p, heading, "two", &format!("{custom}@old"));
    for (target, expected) in [(base, line), (custom, heading)] {
        let plan = p
            .preview_voice_switch(VoiceSwitch::Model(format!("{target}@new")), "local")
            .unwrap();
        assert_eq!(plan.segment_ids, [expected]);
        // 只是快照变了：启动时不静默作废，只计数供界面提示
        let new = format!("{target}@new");
        assert_eq!(p.mark_stale_unless_profile(&new).unwrap(), 0);
        assert_eq!(p.outdated_count(&new).unwrap(), 1);
        assert_eq!(p.outdated_count(target).unwrap(), 0);
        // 目录读不到时目标是裸名，不算变化
        assert!(
            !p.preview_voice_switch(VoiceSwitch::Model(target.into()), "local")
                .unwrap()
                .changed
        );
        assert_eq!(
            p.mark_stale_unless_profile(&new.replace("1.7b", "0.6b"))
                .unwrap(),
            1
        );
        assert_eq!(p.candidate(expected).unwrap().status, SegmentStatus::Stale);
    }
}

#[test]
fn narrator_respects_role_voice_and_overrides_and_only_prices_spoken_text() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, fixed) = fixture(dir.path());
    p.set_character_voice(role, Some("volc:role")).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let second = p.chapters().unwrap()[1].id;
    p.set_chapter_narrate(second, false).unwrap();
    let rows = p.segments(ch, 0, 100).unwrap();
    let blank = rows[1].id;
    p.set_spoken_text(blank, "　").unwrap();
    let pause = rows
        .iter()
        .find(|s| s.kind == SegmentKind::Pause)
        .unwrap()
        .id;
    let expected: Vec<_> = rows
        .iter()
        .map(|s| s.id)
        .filter(|id| ![blank, pause, line, fixed].contains(id))
        .collect();
    let old = p.candidate(fixed).unwrap();
    let plan = p
        .preview_voice_switch(VoiceSwitch::Narrator(Some("volc:n".into())), "local")
        .unwrap();
    assert_eq!(plan.segment_ids, expected);
    assert_eq!(plan.cloud_chars.len(), expected.len());
    let rev = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(fixed).unwrap(), old);
    p.replay_edit(rev, false).unwrap();
    assert!(
        p.preview_voice_switch(
            VoiceSwitch::Segment(pause, Some("volc:bad".into())),
            "local"
        )
        .is_err()
    );
}

#[test]
fn changing_only_the_binding_does_not_rebill_the_same_effective_voice() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    p.set_character_voice(role, Some("volc:a")).unwrap();
    ready(&p, line, "same", "volc");
    let change = VoiceSwitch::Segment(line, Some("volc:a".into()));
    let before = p.candidate(line).unwrap();
    let plan = p.preview_voice_switch(change, "local").unwrap();
    assert!(plan.changed && plan.segment_ids.is_empty() && plan.cloud_chars.is_empty());
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(line).unwrap().rev, before.rev);
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
    p.replay_edit(revision, false).unwrap();
    assert_eq!(p.candidate(line).unwrap(), before);
}

#[test]
fn dual_profiles_compare_independently_and_undo_in_one_step() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, fixed) = fixture(dir.path());
    let heading = p.segments(p.chapters().unwrap()[0].id, 0, 1).unwrap()[0].id;
    let base = "qwen3-tts-1.7b-base-8bit@clone";
    let custom = "qwen3-tts-1.7b-customvoice-8bit@custom";
    ready(&p, line, "base", base);
    ready(&p, heading, "preset", custom);
    let preview = |preset: &str, clone: &str| {
        p.preview_voice_switch(
            VoiceSwitch::Profiles {
                model_profile: preset.into(),
                clone_model_profile: clone.into(),
            },
            "local",
        )
        .unwrap()
    };
    assert!(!preview(custom, base).changed);
    assert_eq!(preview(&format!("{custom}2"), base).segment_ids, [heading]);
    assert_eq!(preview(custom, &format!("{base}2")).segment_ids, [line]);
    let both = preview(&format!("{custom}2"), &format!("{base}2"));
    assert_eq!(both.segment_ids, [heading, line]);
    assert!(both.cloud_chars.is_empty());
    let revision = p.accept_voice_switch(&both).unwrap();
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Stale);
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Stale);
    assert_eq!(p.candidate(fixed).unwrap().status, SegmentStatus::Ready);
    p.replay_edit(revision, false).unwrap();
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Ready);
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Ready);
}

#[test]
fn binding_only_plan_rejects_regeneration_even_when_the_voice_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, _) = fixture(dir.path());
    let change = VoiceSwitch::Segment(line, Some("local".into()));
    let plan = p.preview_voice_switch(change, "local").unwrap();
    assert!(plan.changed && plan.segment_ids.is_empty());
    p.bump_nonce(line).unwrap();
    assert_eq!(p.edit_revision().unwrap(), plan.revision);
    assert!(p.accept_voice_switch(&plan).is_err());
    assert_eq!(p.candidate(line).unwrap().voice_override, None);
}

#[test]
fn finished_audio_does_not_reject_a_plan_but_real_changes_do() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    let heading = p.segments(p.chapters().unwrap()[0].id, 0, 1).unwrap()[0].id;
    let preview = || {
        p.preview_voice_switch(VoiceSwitch::Narrator(Some("volc:n".into())), "local")
            .unwrap()
    };
    let plan = preview();
    assert!(plan.segment_ids.contains(&heading));
    ready(&p, heading, "done", "small");
    let again = preview();
    assert_eq!(plan.segment_ids, again.segment_ids);
    assert_eq!(plan.cloud_chars, again.cloud_chars);
    let revision = p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Stale);
    p.replay_edit(revision, false).unwrap();
    // 改稿、换角色声音、单句换声音都让范围或费用变化
    let plan = preview();
    p.set_spoken_text(heading, "改长了的标题").unwrap();
    assert!(p.accept_voice_switch(&plan).is_err());
    let plan = preview();
    p.set_character_voice(role, Some("volc:role")).unwrap();
    assert!(p.accept_voice_switch(&plan).is_err());
    let plan = preview();
    p.set_segment_voice_override(line, Some("volc:n")).unwrap();
    assert!(p.accept_voice_switch(&plan).is_err());
}

#[test]
fn moving_a_line_from_narrator_to_a_role_with_the_same_voice_rebuilds_its_emotion() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    let characters = p.characters().unwrap();
    let narrator = characters.iter().find(|c| c.is_narrator).unwrap().id;
    p.set_segment_speaker(line, narrator).unwrap();
    ready(&p, line, "calm", "small");
    let change = VoiceSwitch::Speaker(vec![line], role);
    // 没有情绪：声音没变就不重做
    let plan = p.preview_voice_switch(change.clone(), "local").unwrap();
    assert!(plan.changed && plan.segment_ids.is_empty());
    p.set_segment_emotion(line, Emotion::Angry, 0.9).unwrap();
    ready(&p, line, "calm", "small");
    let plan = p.preview_voice_switch(change, "local").unwrap();
    assert_eq!(plan.segment_ids, [line]);
    p.accept_voice_switch(&plan).unwrap();
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Stale);
    // 单人模式不带情绪，不重做
    p.set_narration_mode(NarrationMode::Single).unwrap();
    ready(&p, line, "plain", "small");
    let back = p
        .preview_voice_switch(VoiceSwitch::Speaker(vec![line], narrator), "local")
        .unwrap();
    assert!(back.changed && back.segment_ids.is_empty());
}

#[test]
fn oversized_switch_can_be_applied_permanently_only_with_consent() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, _, _) = fixture(dir.path());
    let heading = p.segments(p.chapters().unwrap()[0].id, 0, 1).unwrap()[0].id;
    ready(&p, heading, "keep", "small");
    let plan = p
        .preview_voice_switch(VoiceSwitch::Narrator(Some("qwen3:n".into())), "local")
        .unwrap();
    aw_project::override_history_byte_limit(Some(1));
    let refused = p.accept_voice_switch_with(&plan, None, false);
    let untouched = p.default_voice_id().unwrap();
    let done = p.accept_voice_switch_with(&plan, None, true);
    aw_project::override_history_byte_limit(None);
    assert_eq!(refused.unwrap(), SwitchOutcome::TooLargeToUndo);
    assert_eq!(untouched, None);
    assert_eq!(done.unwrap(), SwitchOutcome::AppliedWithoutUndo);
    assert_eq!(p.default_voice_id().unwrap().as_deref(), Some("qwen3:n"));
    assert_eq!(p.candidate(heading).unwrap().status, SegmentStatus::Stale);
    let status = p.edit_status().unwrap();
    assert!(status.undo.is_none() && status.notice.is_some());
}

#[test]
fn profile_settings_travel_with_the_history_step() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, _) = fixture(dir.path());
    let step = SettingsStep {
        from: "旧偏好".into(),
        to: "新偏好".into(),
    };
    let plan = p
        .preview_voice_switch(VoiceSwitch::Model("big".into()), "local")
        .unwrap();
    let outcome = p
        .accept_voice_switch_with(&plan, Some(&step), false)
        .unwrap();
    let SwitchOutcome::Applied(revision) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(p.candidate(line).unwrap().status, SegmentStatus::Stale);
    let p = Project::open(p.path()).unwrap();
    let undo = p.replay_settings(revision, false).unwrap().unwrap();
    assert_eq!((undo.from.as_str(), undo.to.as_str()), ("新偏好", "旧偏好"));
    assert!(p.replay_settings(revision, true).unwrap().is_none());
    assert!(p.replay_settings(revision - 1, false).is_err());
    p.replay_edit(revision, false).unwrap();
    let now = p.edit_revision().unwrap();
    assert_eq!(p.replay_settings(now, true).unwrap().unwrap(), step);
    // 更早的普通编辑没有绑定偏好
    assert!(p.replay_settings(now, false).unwrap().is_none());
}

/// 暂不朗读的章不计费、不进影响范围，但成品会作废，计划里必须写明。
#[test]
fn plan_reports_audio_lost_in_chapters_that_are_not_narrated() {
    let dir = tempfile::tempdir().unwrap();
    let (p, role, line, _) = fixture(dir.path());
    let chapter = p.candidate(line).unwrap().chapter_id;
    let change = || VoiceSwitch::Character(role, Some("qwen3:new".into()));
    let plan = p.preview_voice_switch(change(), "local").unwrap();
    assert_eq!(plan.muted_ready, 0, "朗读章的句子已经在影响范围里");
    p.set_chapter_narrate(chapter, false).unwrap();
    let plan = p.preview_voice_switch(change(), "local").unwrap();
    assert!(plan.segment_ids.is_empty() && plan.cloud_chars.is_empty());
    assert_eq!(plan.muted_ready, 1, "单独指定声音的那句不受影响");
    p.accept_voice_switch(&plan).unwrap();
    assert_eq!(
        p.candidate(line).unwrap().status,
        aw_project::SegmentStatus::Stale
    );
    let again = VoiceSwitch::Character(role, Some("qwen3:other".into()));
    let plan = p.preview_voice_switch(again, "local").unwrap();
    assert_eq!(plan.muted_ready, 0, "已经没有成品，不必确认");
}
