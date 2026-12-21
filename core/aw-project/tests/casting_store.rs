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

fn assert_expired(p: &Project, id: i64) {
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Paused);
    assert!(job.error.as_deref().unwrap().contains("重新选角"));
    assert_eq!((job.cursor_chapter, job.cursor_batch), (None, 0));
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
    // 迟到的请求、暂停回调和崩溃后的续跑均不能恢复游标或覆盖失效原因。
    assert!(
        p.save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (1, 2))
            .is_err()
    );
    for state in [
        CastingState::Paused,
        CastingState::Running,
        CastingState::PendingReview,
    ] {
        assert!(p.update_casting_job(state, Some((1, 2)), None).is_err());
    }
    assert!(p.apply_casting(&Default::default(), &|_| vec![]).is_err());
    assert_eq!(p.casting_job().unwrap().unwrap(), job);
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
}

#[test]
fn editing_context_expires_jobs_across_connections_and_reopen() {
    for state in [
        CastingState::Running,
        CastingState::Paused,
        CastingState::PendingReview,
    ] {
        let (_dir, worker) = open();
        let editor = Project::open(worker.path()).unwrap();
        let id = dialogue_ids(&worker)[0];
        let chapter = worker.segment(id).unwrap().chapter_id;
        worker.create_casting_job("fake", r#""Book""#).unwrap();
        worker
            .save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (chapter, 1))
            .unwrap();
        worker.update_casting_job(state, None, None).unwrap();
        let context = editor
            .segments(chapter, 0, 100)
            .unwrap()
            .into_iter()
            .find(|s| s.kind == SegmentKind::Narration)
            .unwrap();
        let new = editor
            .update_segment_text(context.id, "苏晴问道：")
            .unwrap();
        assert_eq!(new[0].text_raw, "苏晴问道：");
        assert_expired(&worker, id);
        let reopened = Project::open(worker.path()).unwrap();
        assert_expired(&reopened, id);
        reopened.discard_casting().unwrap();
        reopened.create_casting_job("fake", r#""Book""#).unwrap();
        reopened
            .save_casting_batch(&[line(id, "苏晴")], &[], (chapter, 1))
            .unwrap();
        assert_eq!(reopened.casting_drafts().unwrap().len(), 1);
    }
}

#[test]
fn book_tracks_narrated_chapters_and_only_real_scope_changes() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = p.segment(id).unwrap().chapter_id;
    p.set_chapter_narrate(ch, false).unwrap();
    p.create_casting_job("fake", r#""Book""#).unwrap();
    let new = p.update_segment_text(id, "“明天走。”").unwrap();
    p.set_chapter_narrate(ch, false).unwrap();
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    p.set_chapter_narrate(ch, true).unwrap();
    assert_expired(&p, new[0].id);
    p.discard_casting().unwrap();
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.set_spoken_text(new[0].id, "明天走").unwrap();
    p.update_casting_job(CastingState::Paused, None, None)
        .unwrap();
    p.set_chapter_narrate(ch, false).unwrap();
    assert_expired(&p, new[0].id);
}

#[test]
fn explicit_scope_ignores_other_chapters_but_tracks_selected_text() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = p.segment(id).unwrap().chapter_id;
    let other = p
        .chapters()
        .unwrap()
        .into_iter()
        .find(|c| c.id != ch && c.narrate)
        .unwrap();
    p.set_chapter_narrate(ch, false).unwrap();
    let scope = serde_json::json!({"Chapters": [ch]}).to_string();
    p.create_casting_job("fake", &scope).unwrap();
    p.save_casting_batch(&[line(id, "林舟")], &[], (ch, 1))
        .unwrap();
    let context = p
        .segments(other.id, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    p.update_segment_text(context.id, "无关章节").unwrap();
    p.set_chapter_narrate(other.id, false).unwrap();
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 1);
    assert_eq!(p.casting_drafts().unwrap().len(), 1);
    let new = p.update_segment_text(id, "“再见。”").unwrap();
    assert_expired(&p, new[0].id);
}

#[test]
fn upgrade_from_v8_does_not_trust_unversioned_cursor() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (1, 1))
        .unwrap();
    let path = p.path().to_owned();
    drop(p);
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute_batch(
        "ALTER TABLE casting_job DROP COLUMN plan_version;
                        UPDATE schema_version SET version = 8;",
    )
    .unwrap();
    drop(conn);
    let reopened = Project::open(&path).unwrap();
    assert_expired(&reopened, id);
}

#[test]
fn lock_between_review_and_commit_rolls_back_the_entire_correction() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let chapter = p.segment(id).unwrap().chapter_id;
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(&[line(id, "林舟")], &[character("林舟")], (chapter, 1))
        .unwrap();
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    let plan = aw_project::ApplyPlan {
        characters: vec![aw_project::PlanCharacter {
            key: "林舟".into(),
            existing_id: None,
            name: "林舟".into(),
            aliases: vec![],
            gender: Gender::Male,
            age: AgeGroup::Young,
            description: String::new(),
        }],
        lines: vec![aw_project::PlanLine {
            segment_id: id,
            character_key: Some("林舟".into()),
            emotion: Emotion::Happy,
            intensity: 0.5,
            confidence: 0.9,
        }],
    };
    let editor = Project::open(p.path()).unwrap();
    editor
        .set_segment_speaker(id, p.characters().unwrap()[0].id)
        .unwrap();
    let before = p.segment(id).unwrap();
    let result =
        p.apply_casting_with_corrections(&plan, &|_, _| panic!("不应分配声音"), &[id].into());
    assert!(matches!(result, Err(ProjectError::Invalid(_))));
    assert_eq!(p.segment(id).unwrap(), before);
    assert_eq!(p.characters().unwrap().len(), 1);
    assert_eq!(
        p.casting_job().unwrap().unwrap().state,
        CastingState::PendingReview
    );
    assert_eq!(p.casting_draft_characters().unwrap().len(), 1);
}
