// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务与草稿的读写。

mod common;

use aw_project::{
    AgeGroup, BatchTarget, CastingState, DraftCharacter, DraftLine, Emotion, Gender, Project,
    ProjectError, SegmentKind,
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
        person_id: None,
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
        person_id: None,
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

/// 一批结果的落点：读章版本号，`next` 为空表示补跑（不推进主游标）。
fn at(p: &Project, chapter: i64, next: Option<u32>) -> BatchTarget {
    BatchTarget {
        chapter_id: chapter,
        epoch: p.chapter_casting_epoch(chapter).unwrap(),
        next_batch: next,
    }
}

fn chapter_of(p: &Project, id: i64) -> i64 {
    p.segment(id).unwrap().chapter_id
}

#[test]
fn save_batch_advances_cursor_and_upserts() {
    let (_d, p) = open();
    p.create_casting_job("openai", "{}").unwrap();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    assert!(
        p.save_casting_batch(
            &[line(id, "林舟")],
            &[character("林舟")],
            at(&p, ch, Some(1))
        )
        .unwrap()
    );
    // 同一句再存一次：覆盖而不是重复
    let mut again = line(id, "苏晴");
    again.batch_no = 1;
    p.save_casting_batch(&[again], &[character("林舟")], at(&p, ch, Some(2)))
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
    assert_eq!(job.cursor_chapter, Some(ch));
    assert_eq!(job.cursor_batch, 2);
    // 补跑的批不推进主游标
    p.save_casting_batch(&[line(id, "林舟")], &[], at(&p, ch, None))
        .unwrap();
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 2);
    p.update_casting_job(CastingState::Paused, None, Some("网络断了"))
        .unwrap();
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Paused);
    assert_eq!(job.error.as_deref(), Some("网络断了"));
    assert_eq!(job.cursor_batch, 2, "不给游标时保持原值");
}

#[test]
fn batch_lines_outside_its_chapter_are_not_written() {
    let (_d, p) = open();
    p.create_casting_job("openai", "{}").unwrap();
    let id = dialogue_ids(&p)[0];
    let other = p
        .chapters()
        .unwrap()
        .into_iter()
        .find(|c| c.id != chapter_of(&p, id))
        .unwrap();
    assert!(
        p.save_casting_batch(&[line(id, "林舟")], &[], at(&p, other.id, Some(1)))
            .unwrap()
    );
    assert!(p.casting_drafts().unwrap().is_empty());
}

#[test]
fn discard_clears_all() {
    let (_d, p) = open();
    p.create_casting_job("openai", r#""Book""#).unwrap();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    p.update_segment_text(id, "“走。”").unwrap();
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    p.discard_casting().unwrap();
    assert!(p.casting_job().unwrap().is_none());
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
    assert!(p.casting_redo_chapters().unwrap().is_empty());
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
    let ch = chapter_of(&p, id);
    p.save_casting_batch(&[line(id, "林舟")], &[], at(&p, ch, Some(1)))
        .unwrap();
    p.update_segment_text(id, "“走吧。”“快走。”").unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
}

/// 项目升级（v9 之前的任务）或范围记录损坏：整个任务作废，迟到的写回一律拒绝。
fn assert_expired(p: &Project, id: i64) {
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Paused);
    assert!(job.error.as_deref().unwrap().contains("重新选角"));
    assert_eq!((job.cursor_chapter, job.cursor_batch), (None, 0));
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
    let ch = chapter_of(p, id);
    assert!(
        p.save_casting_batch(
            &[line(id, "林舟")],
            &[character("林舟")],
            at(p, ch, Some(2))
        )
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

/// 回归：在飞请求读正文后，另一个连接改了同章（包括改掉最后一句，新句复用旧 ID）。
/// 迟到的结果必须整批拒绝，不能落到新句上，也不能推进游标。
#[test]
fn in_flight_batch_is_rejected_after_its_chapter_changes() {
    let (_dir, worker) = open();
    let editor = Project::open(worker.path()).unwrap();
    worker.create_casting_job("fake", r#""Book""#).unwrap();
    // 全书最后一句：删掉重建时 SQLite 会把它的 ID 复用给新句
    let last = dialogue_ids(&worker).into_iter().max().unwrap();
    let ch = chapter_of(&worker, last);
    let stale = at(&worker, ch, Some(1));
    let new = editor
        .update_segment_text(last, "“我们改天再走。”")
        .unwrap();
    assert_eq!(new.len(), 1);
    assert!(
        !worker
            .save_casting_batch(
                &[line(last, "林舟"), line(new[0].id, "林舟")],
                &[character("林舟")],
                stale
            )
            .unwrap(),
        "章正文变了，旧批结果必须拒绝"
    );
    assert!(worker.casting_drafts().unwrap().is_empty());
    assert!(worker.casting_draft_characters().unwrap().is_empty());
    let job = worker.casting_job().unwrap().unwrap();
    assert_eq!((job.cursor_chapter, job.cursor_batch), (None, 0));
    assert_eq!(job.state, CastingState::Running, "只拒绝这一批，任务不作废");
    // 按新正文重读后可以照常保存
    assert!(
        worker
            .save_casting_batch(&[line(new[0].id, "苏晴")], &[], at(&worker, ch, Some(1)))
            .unwrap()
    );
    assert_eq!(worker.casting_drafts().unwrap().len(), 1);
}

/// 回归：改其他章不影响正在跑的章。
#[test]
fn edits_elsewhere_do_not_reject_the_in_flight_chapter() {
    let (_dir, p) = open();
    p.create_casting_job("fake", r#""Book""#).unwrap();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    let target = at(&p, ch, Some(1));
    let other = p
        .chapters()
        .unwrap()
        .into_iter()
        .find(|c| c.id != ch && c.narrate)
        .unwrap();
    let context = p
        .segments(other.id, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    p.update_segment_text(context.id, "另一章改了。").unwrap();
    assert!(
        p.save_casting_batch(&[line(id, "林舟")], &[], target)
            .unwrap()
    );
    assert_eq!(p.casting_drafts().unwrap().len(), 1);
    assert!(
        p.casting_redo_chapters().unwrap().is_empty(),
        "后面的章还没跑过，无需补跑"
    );
}

/// 待审核时修改旁白：清掉本章的草稿，旧计划不能提交。
#[test]
fn pending_review_edit_invalidates_chapter_and_blocks_old_plan() {
    let (_dir, p) = open();
    let editor = Project::open(p.path()).unwrap();
    let ids = dialogue_ids(&p);
    let id = ids[0];
    let ch = chapter_of(&p, id);
    p.create_casting_job("fake", r#""Book""#).unwrap();
    // 前插一段：同章的旁白句改成多句，之后的句子整体后移
    let context = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    editor
        .update_segment_text(context.id, "新的一段。又一句。")
        .unwrap();
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::PendingReview);
    assert_eq!(job.error, None);
    assert!(
        p.casting_drafts().unwrap().is_empty(),
        "相邻台词也依赖旧旁白"
    );
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    // 再改掉这句台词：草稿随句删除，应用时旧计划里的这一句不得写到新句上
    let before = p.segment(id).unwrap();
    let new = editor.update_segment_text(id, "“改天吧。”").unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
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
            segment_id: new[0].id,
            character_key: Some("林舟".into()),
            emotion: Emotion::Angry,
            intensity: 0.9,
            confidence: 0.95,
        }],
    };
    assert!(p.apply_casting(&plan, &|_| vec![]).is_err());
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    assert!(p.characters().unwrap().iter().all(|c| c.name != "林舟"));
    let after = p.segment(new[0].id).unwrap();
    assert_eq!(
        after.character_id, before.character_id,
        "改过的句子保持原说话人"
    );
    assert_eq!(after.emotion, before.emotion);
}

/// 已暂停：改已跑过的章记为补跑；改还没跑到的章什么都不用记；任务都不作废。
#[test]
fn paused_edit_marks_only_processed_chapters_for_redo() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    p.update_casting_job(CastingState::Paused, None, Some("已暂停"))
        .unwrap();
    let later = p
        .chapters()
        .unwrap()
        .into_iter()
        .rev()
        .find(|c| c.narrate)
        .unwrap();
    assert_ne!(later.id, ch);
    let narration = p
        .segments(later.id, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    p.update_segment_text(narration.id, "后面的章改了。")
        .unwrap();
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    // 改游标所在章（暂停后改分批边界）：整章补跑，旧游标不再用于这一章
    let context = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    let edited = p
        .update_segment_text(context.id, "他说：“等等。”“好。”")
        .unwrap();
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::Paused);
    assert_eq!(job.error.as_deref(), Some("已暂停"));
    assert!(p.casting_drafts().unwrap().is_empty());
    // 续跑照常
    p.update_casting_job(CastingState::Running, None, None)
        .unwrap();
    // 补跑完一章：版本对得上才清掉标记
    let stale = at(&p, ch, None);
    p.update_segment_text(edited[0].id, "他说：“等一下。”")
        .unwrap();
    assert!(
        !p.finish_casting_chapter(ch, stale.epoch, &p.casting_locks(ch).unwrap())
            .unwrap()
    );
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    assert!(
        p.finish_casting_chapter(ch, at(&p, ch, None).epoch, &p.casting_locks(ch).unwrap())
            .unwrap()
    );
    assert!(p.casting_redo_chapters().unwrap().is_empty());
}

#[test]
fn narrate_toggle_only_touches_that_chapter() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    let target = at(&p, ch, Some(2));
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    let other = p
        .chapters()
        .unwrap()
        .into_iter()
        .find(|c| c.id != ch && c.narrate)
        .unwrap();
    // 关掉别的章：不影响本章草稿
    p.set_chapter_narrate(other.id, false).unwrap();
    assert_eq!(p.casting_drafts().unwrap().len(), 1);
    // 打开：该章没选过，记为待重选，不作废全书
    p.set_chapter_narrate(other.id, true).unwrap();
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![other.id]);
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(job.state, CastingState::PendingReview);
    assert_eq!(job.error, None);
    // 关掉已选过的章：只删该章草稿，并拒绝该章在飞的结果
    p.update_casting_job(CastingState::Running, None, None)
        .unwrap();
    p.set_chapter_narrate(ch, false).unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(
        !p.save_casting_batch(&[line(id, "林舟")], &[], target)
            .unwrap()
    );
    assert!(p.casting_drafts().unwrap().is_empty());
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![other.id]);
    p.set_chapter_narrate(other.id, false).unwrap();
    assert!(
        p.casting_redo_chapters().unwrap().is_empty(),
        "关掉的章不再待重选"
    );
}

#[test]
fn explicit_scope_ignores_other_chapters_but_tracks_selected_text() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    let other = p
        .chapters()
        .unwrap()
        .into_iter()
        .find(|c| c.id != ch && c.narrate)
        .unwrap();
    p.set_chapter_narrate(ch, false).unwrap();
    let scope = serde_json::json!({"Chapters": [ch]}).to_string();
    p.create_casting_job("fake", &scope).unwrap();
    p.save_casting_batch(&[line(id, "林舟")], &[], at(&p, ch, Some(1)))
        .unwrap();
    let context = p
        .segments(other.id, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    p.update_segment_text(context.id, "无关章节").unwrap();
    p.set_chapter_narrate(other.id, false).unwrap();
    // 指定章节的任务不看朗读开关
    p.set_chapter_narrate(ch, true).unwrap();
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 1);
    assert_eq!(p.casting_drafts().unwrap().len(), 1);
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    let new = p.update_segment_text(id, "“再见。”").unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    assert_eq!(new.len(), 1);
}

#[test]
fn corrupt_scope_still_expires_conservatively() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    p.create_casting_job("fake", r#"{"broken":1}"#).unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    let new = p.update_segment_text(id, "“再见。”").unwrap();
    assert_expired(&p, new[0].id);
}

#[test]
fn upgrade_from_v8_does_not_trust_unversioned_cursor() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let ch = chapter_of(&p, id);
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, ch, Some(1)),
    )
    .unwrap();
    let path = p.path().to_owned();
    drop(p);
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute_batch(
        "ALTER TABLE casting_job DROP COLUMN plan_version;
         DROP TRIGGER IF EXISTS casting_lock_changed;
         DROP TABLE casting_redo_chapter;
         ALTER TABLE chapter DROP COLUMN casting_epoch;
         UPDATE schema_version SET version = 8;",
    )
    .unwrap();
    drop(conn);
    let reopened = Project::open(&path).unwrap();
    let error = reopened.casting_job().unwrap().unwrap().error.unwrap();
    assert!(
        error.contains("升级") && error.contains("重新选角"),
        "{error}"
    );
    assert_expired(&reopened, id);
}

#[test]
fn lock_between_review_and_commit_rolls_back_the_entire_correction() {
    let (_dir, p) = open();
    let id = dialogue_ids(&p)[0];
    let chapter = p.segment(id).unwrap().chapter_id;
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(
        &[line(id, "林舟")],
        &[character("林舟")],
        at(&p, chapter, Some(1)),
    )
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
