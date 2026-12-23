// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 切换预览与撤销。用本机假引擎验证缓存，不产生云端请求。

mod cloud_common;

use aw_ffi::{AgeGroup, Gender, VoiceSwitch, VoiceSwitchAssignment};

#[test]
fn batch_quotes_only_changed_lines_with_per_line_rounding() {
    let dir = tempfile::tempdir().unwrap();
    let (p, chapter, line, role) = cloud_common::dialogue_project(dir.path());
    let other = p
        .add_character("乙".into(), Gender::Male, AgeGroup::Adult)
        .unwrap();
    let heading = p.segments(chapter, 0, 1).unwrap()[0].id;
    let narration = p.segments(chapter, 1, 1).unwrap()[0].id;
    p.set_segment_speaker(narration, other).unwrap();
    p.set_segment_voice_override(heading, Some("volc:unrelated".into()))
        .unwrap();
    p.set_spoken_text(line, "一🦊".into()).unwrap();
    p.set_spoken_text(narration, "二".into()).unwrap();
    let before = p.characters().unwrap();
    let change = VoiceSwitch::Batch {
        assignments: [role, other]
            .map(|character_id| VoiceSwitchAssignment {
                character_id,
                voice_id: Some("volc:new".into()),
            })
            .to_vec(),
    };
    let plan = p.preview_voice_switch(change, "default".into(), 1).unwrap();
    assert_eq!(p.characters().unwrap(), before);
    assert_eq!(plan.chapter_ids, [chapter]);
    assert_eq!(plan.segment_ids, [narration, line]);
    assert_eq!(plan.cloud.segments, 2);
    assert_eq!(plan.cloud.chars, 3);
    assert_eq!(plan.cloud.cost_micro_yuan, 2);
    let mut forged = plan.clone();
    forged.cloud.cost_micro_yuan = 0;
    assert!(p.accept_voice_switch(forged).is_err());
    let revision = p.accept_voice_switch(plan.clone()).unwrap();
    assert!(p.accept_voice_switch(plan).is_err());
    assert_eq!(
        p.estimate_cloud_cost("default".into(), 1).unwrap().segments,
        3
    );
    p.replay_edit(revision, false).unwrap();
    assert_eq!(p.characters().unwrap(), before);
}

#[test]
fn clearing_an_override_uses_character_before_book_and_rejects_foreign_plans() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, role) = cloud_common::dialogue_project(dir.path());
    p.set_default_voice_id(Some("local".into())).unwrap();
    p.set_character_voice(role, Some("volc:role".into()))
        .unwrap();
    p.set_segment_voice_override(line, Some("local".into()))
        .unwrap();
    let change = VoiceSwitch::Segment {
        segment_id: line,
        voice_id: None,
    };
    let plan = p
        .preview_voice_switch(change, "default".into(), 10_000)
        .unwrap();
    assert_eq!(plan.segment_ids, [line]);
    assert_eq!(plan.cloud.segments, 1);
    assert_eq!(
        plan.cloud.cost_micro_yuan,
        p.segment(line).unwrap().text_spoken.chars().count() as u64
    );
    let second = tempfile::tempdir().unwrap();
    let (other, _, _, _) = cloud_common::dialogue_project(second.path());
    other.set_default_voice_id(Some("local".into())).unwrap();
    other
        .set_character_voice(role, Some("volc:role".into()))
        .unwrap();
    other
        .set_segment_voice_override(line, Some("local".into()))
        .unwrap();
    assert_eq!(other.edit_status().unwrap().revision, plan.revision);
    assert!(other.accept_voice_switch(plan.clone()).is_err());
    let revision = p.accept_voice_switch(plan).unwrap();
    assert_eq!(p.segment(line).unwrap().voice_override, None);
    p.replay_edit(revision, false).unwrap();
    assert_eq!(
        p.segment(line).unwrap().voice_override.as_deref(),
        Some("local")
    );
}

#[test]
fn referenced_voices_include_all_explicit_bindings_even_outside_narration() {
    let dir = tempfile::tempdir().unwrap();
    let (p, chapter, line, role) = cloud_common::dialogue_project(dir.path());
    assert!(p.referenced_voice_ids().unwrap().is_empty());
    p.set_default_voice_id(Some("clone:book".into())).unwrap();
    p.set_character_voice(role, Some("volc:role".into()))
        .unwrap();
    p.set_segment_voice_override(line, Some("clone:line".into()))
        .unwrap();
    let unused = p
        .add_character("丙".into(), Gender::Male, AgeGroup::Adult)
        .unwrap();
    p.set_character_voice(unused, Some("clone:book".into()))
        .unwrap();
    p.set_chapter_narrate(chapter, false).unwrap();
    assert_eq!(
        p.referenced_voice_ids().unwrap(),
        ["clone:book", "clone:line", "volc:role"]
    );
    let plan = p
        .preview_voice_switch(
            VoiceSwitch::Profiles {
                model_profile: "qwen3-tts-1.7b-customvoice-8bit".into(),
                clone_model_profile: "qwen3-tts-1.7b-base-8bit".into(),
            },
            "local".into(),
            10_000,
        )
        .unwrap();
    assert!(!plan.changed);
}

#[test]
fn undo_after_rerender_and_gc_uses_the_original_wav_without_synthesis() {
    use aw_ffi::{CoreEvent, Renderer};
    use cloud_common::{Events, FakeTts, config};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (p, chapter, line, role) = cloud_common::dialogue_project(dir.path());
    let engine = Arc::new(FakeTts::default());
    let start = || {
        let events = Arc::new(Events::default());
        let renderer =
            Renderer::start(p.clone(), engine.clone(), events.clone(), config()).unwrap();
        (renderer, events)
    };
    let render = || {
        let (renderer, events) = start();
        renderer.enqueue_chapter(chapter).unwrap();
        events.wait("本章完成", |e| {
            e.contains(&CoreEvent::ChapterReady {
                chapter_id: chapter,
            })
        });
        renderer.gc_cache().unwrap();
        futures::executor::block_on(renderer.shutdown());
    };
    render();
    let old = p.segment_audio_path(line).unwrap().unwrap();
    let before = engine.requests.lock().unwrap().len();
    let change = VoiceSwitch::Character {
        character_id: role,
        voice_id: Some("qwen3:serena".into()),
    };
    let plan = p
        .preview_voice_switch(change, config().voice_id_default, 1)
        .unwrap();
    assert_eq!(plan.segment_ids, [line]);
    let revision = p.accept_voice_switch(plan).unwrap();
    render();
    assert_eq!(engine.requests.lock().unwrap().len(), before + 1);
    assert_ne!(p.segment_audio_path(line).unwrap().unwrap(), old);
    p.replay_edit(revision, false).unwrap();
    let (renderer, _) = start();
    renderer.gc_cache().unwrap();
    assert_eq!(p.segment_audio_path(line).unwrap().unwrap(), old);
    assert!(hound::WavReader::open(&old).unwrap().duration() > 0);
    futures::executor::block_on(renderer.shutdown());
    assert_eq!(engine.requests.lock().unwrap().len(), before + 1);
}

#[test]
fn bulk_preview_never_includes_even_one_locked_line() {
    let dir = tempfile::tempdir().unwrap();
    let (p, chapter, line, role) = cloud_common::dialogue_project(dir.path());
    assert!(p.segment(line).unwrap().speaker_locked);
    assert!(
        p.speaker_switch_ids(chapter, Some(role), None)
            .unwrap()
            .is_empty()
    );
    assert!(p.speaker_switch_ids(chapter, None, None).is_err());
    let other = tempfile::tempdir().unwrap();
    let fresh = cloud_common::make_project(other.path(), "第一章 雨\n\n张三说：“快走！”\n");
    let chapter = fresh.chapters().unwrap()[0].id;
    let ids = fresh
        .speaker_switch_ids(chapter, None, Some("张三".into()))
        .unwrap();
    assert_eq!(ids.len(), 1);
    assert!(!fresh.segment(ids[0]).unwrap().speaker_locked);
}

#[test]
fn profile_switch_carries_settings_through_undo_and_redo() {
    use aw_ffi::{SettingsStep, VoiceSwitchOutcome};

    let dir = tempfile::tempdir().unwrap();
    let (p, _, _, _) = cloud_common::dialogue_project(dir.path());
    let step = SettingsStep {
        from: "大".into(),
        to: "小".into(),
    };
    let change = VoiceSwitch::Narrator {
        voice_id: Some("qwen3:serena".into()),
    };
    let plan = p.preview_voice_switch(change, "local".into(), 1).unwrap();
    let outcome = p
        .apply_voice_switch(plan.clone(), Some(step.clone()), false)
        .unwrap();
    let revision = plan.revision + 1;
    assert_eq!(outcome, VoiceSwitchOutcome::Applied { revision });
    assert!(p.apply_voice_switch(plan, None, false).is_err());
    let undo = p.replay_settings(revision, false).unwrap().unwrap();
    assert_eq!((undo.from, undo.to), ("小".into(), "大".into()));
    p.replay_edit(revision, false).unwrap();
    let redo = p.replay_settings(revision + 1, true).unwrap();
    assert_eq!(redo, Some(step));
    assert_eq!(p.outdated_count("qwen3-tts@new".into()).unwrap(), 0);
}

#[test]
fn segment_voice_and_batch_text_edits_cross_the_ffi() {
    use aw_ffi::{ProjectError, SpokenEdit};

    let dir = tempfile::tempdir().unwrap();
    let (p, _, line, he) = cloud_common::dialogue_project(dir.path());
    p.set_character_voice(he, Some(cloud_common::VOLC.into()))
        .unwrap();
    let v = p.segment_voice(line, "local".into(), 10_000).unwrap();
    let chars = p.segment(line).unwrap().text_spoken.chars().count() as u64;
    assert_eq!((v.voice_id.as_str(), v.cloud), (cloud_common::VOLC, true));
    assert_eq!((v.billed_chars, v.cost_micro_yuan), (chars, chars));

    let edit = || {
        vec![SpokenEdit {
            id: line,
            text: String::new(),
        }]
    };
    let revision = p.edit_status().unwrap().revision;
    assert_eq!(p.set_spoken_texts(revision, edit()).unwrap(), 1);
    let stale = p.set_spoken_texts(revision, edit());
    assert!(
        matches!(stale, Err(ProjectError::Invalid { .. })),
        "{stale:?}"
    );
    let v = p.segment_voice(line, "local".into(), 10_000).unwrap();
    assert_eq!((v.cloud, v.cost_micro_yuan), (false, 0));
}
