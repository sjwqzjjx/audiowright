// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务与草稿的读写。

mod common;

use aw_project::{
    AgeGroup, CastingState, DraftCharacter, DraftLine, Emotion, Gender, Project, ProjectError,
    SegmentKind,
};

fn open() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    (dir, p)
}

fn dialogue_ids(p: &Project) -> Vec<i64> {
    let mut out = Vec::new();
    for ch in p.chapters().unwrap() {
        for s in p.segments(ch.id, 0, 1000).unwrap() {
            if s.kind == SegmentKind::Dialogue {
                out.push(s.id);
            }
        }
    }
    out
}

fn line(segment_id: i64, speaker: &str) -> DraftLine {
    DraftLine {
        segment_id,
        speaker_name: Some(speaker.into()),
        emotion: Emotion::Happy,
        intensity: 0.6,
        confidence: 0.9,
        rule_candidate: Some("林舟".into()),
        batch_no: 0,
    }
}

fn character(name: &str) -> DraftCharacter {
    DraftCharacter {
        name: name.into(),
        aliases: vec!["小林".into()],
        gender: Gender::Male,
        age: AgeGroup::Young,
        description: "主角".into(),
        first_seen_segment: None,
        merge_into: vec!["林总".into()],
    }
}

#[test]
fn create_job_twice_is_busy() {
    let (_d, p) = open();
    assert!(p.casting_job().unwrap().is_none());
    p.create_casting_job("openai", "{\"book\":true}").unwrap();
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Running);
    assert_eq!(job.engine, "openai");
    assert_eq!(job.scope_json, "{\"book\":true}");
    assert_eq!(job.cursor_chapter, None);
    assert!(matches!(
        p.create_casting_job("local", "{}"),
        Err(ProjectError::Busy(_))
    ));
}

#[test]
fn save_batch_advances_cursor_and_upserts() {
    let (_d, p) = open();
    p.create_casting_job("openai", "{}").unwrap();
    let id = dialogue_ids(&p)[0];
    p.save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (5, 1))
        .unwrap();
    // 同一句再存一次：覆盖而不是重复
    let mut again = line(id, "苏晴");
    again.batch_no = 1;
    p.save_casting_batch(&[again], &[character("林舟")], (5, 2))
        .unwrap();
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].speaker_name.as_deref(), Some("苏晴"));
    assert_eq!(drafts[0].emotion, Emotion::Happy);
    assert_eq!(drafts[0].rule_candidate.as_deref(), Some("林舟"));
    let chars = p.casting_draft_characters().unwrap();
    assert_eq!(chars.len(), 1);
    assert_eq!(chars[0].aliases, vec!["小林".to_string()]);
    assert_eq!(chars[0].gender, Gender::Male);
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.cursor_chapter, Some(5));
    assert_eq!(job.cursor_batch, 2);
    p.update_casting_job(CastingState::Paused, None, Some("网络断了"))
        .unwrap();
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Paused);
    assert_eq!(job.error.as_deref(), Some("网络断了"));
    assert_eq!(job.cursor_batch, 2, "不给游标时保持原值");
}

#[test]
fn discard_clears_all() {
    let (_d, p) = open();
    p.create_casting_job("openai", "{}").unwrap();
    let id = dialogue_ids(&p)[0];
    p.save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (1, 1))
        .unwrap();
    p.discard_casting().unwrap();
    assert!(p.casting_job().unwrap().is_none());
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
    // 清空后可以再建
    p.create_casting_job("openai", "{}").unwrap();
}

#[test]
fn draft_cascades_when_segment_deleted() {
    let (_d, p) = open();
    p.create_casting_job("openai", "{}").unwrap();
    let ids = dialogue_ids(&p);
    assert!(!ids.is_empty());
    let id = ids[0];
    p.save_casting_batch(&[line(id, "林舟")], &[], (1, 1))
        .unwrap();
    p.update_segment_text(id, "“走吧。”“快走。”").unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
}
