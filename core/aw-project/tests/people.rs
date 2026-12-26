// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色档案与章级进度（v17）。

mod common;

use aw_project::{
    AgeGroup, BatchTarget, CastingState, DossierUpdate, DraftCharacter, DraftLine, Emotion, Gender,
    Person, PersonHint, PersonKind, PersonLocal, PersonSource, Project, ProjectError, SegmentKind,
};
use rusqlite::Connection;

const BOOK: &str = "第一章 甲\n\n林舟说：“一。”\n\n第二章 乙\n\n林舟说：“二。”\n\n\
第三章 丙\n\n林舟说：“三。”\n";

fn open() -> (tempfile::TempDir, Project, Vec<(i64, i64)>) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let lines = p
        .chapters()
        .unwrap()
        .iter()
        .filter_map(|c| {
            let segs = p.segments(c.id, 0, 99).unwrap();
            let s = segs.iter().find(|s| s.kind == SegmentKind::Dialogue)?;
            Some((c.id, s.id))
        })
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    (dir, p, lines)
}

fn draft(segment_id: i64, person_id: Option<i64>) -> DraftLine {
    DraftLine {
        segment_id,
        speaker_name: Some("林舟".into()),
        person_id,
        emotion: Emotion::Neutral,
        intensity: 0.5,
        confidence: 0.9,
        rule_candidate: None,
        batch_no: 0,
    }
}

fn role(name: &str) -> DraftCharacter {
    DraftCharacter {
        name: name.into(),
        aliases: vec![],
        gender: Gender::Male,
        age: AgeGroup::Adult,
        description: String::new(),
        first_seen_segment: None,
        merge_into: vec![],
        person_id: None,
    }
}

fn person(id: i64, name: &str) -> Person {
    Person {
        id,
        name: name.into(),
        aliases: vec![],
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        kind: PersonKind::Person,
        source: PersonSource::Ai,
        mentions: 5,
        chapter_count: 2,
        first_chapter: None,
        evidence_segment: None,
        character_id: None,
        merged_into: None,
        locked: false,
        excluded: false,
        pending: false,
    }
}

const SCOPE: &str = "\"Book\"";

fn save(p: &Project, (chapter, seg): (i64, i64)) {
    let locks = p.casting_locks(chapter).unwrap();
    let at = BatchTarget {
        chapter_id: chapter,
        epoch: p.chapter_casting_epoch(chapter).unwrap(),
        next_batch: Some(1),
    };
    let ok = p.save_signed_casting_batch(
        &[draft(seg, None)],
        &[role("林舟")],
        at,
        Some((SCOPE, &locks, "签名", "[[],[]]")),
    );
    assert!(ok.unwrap());
}

fn finish(p: &Project, chapter: i64) -> bool {
    p.finish_casting_chapter(
        chapter,
        p.chapter_casting_epoch(chapter).unwrap(),
        &p.casting_locks(chapter).unwrap(),
    )
    .unwrap()
}

#[test]
fn chapters_keep_their_own_progress_in_any_order() {
    let (_d, p, lines) = open();
    let ids: Vec<i64> = lines.iter().map(|l| l.0).collect();
    p.create_casting_job("a", SCOPE).unwrap();
    // 先判完最后一章，再存第一章的一批
    save(&p, lines[2]);
    assert!(finish(&p, ids[2]));
    save(&p, lines[0]);
    assert!(p.casting_chapter_finished(ids[2]).unwrap());
    assert!(!p.casting_chapter_finished(ids[0]).unwrap());
    assert!(!p.finish_casting_if_current(SCOPE, &ids, false).unwrap());
    // 换模型：判完的章留下，没判完的撤下
    p.replace_casting_plan(SCOPE, "\"Book\" ", None).unwrap();
    let left: Vec<i64> = p
        .casting_drafts()
        .unwrap()
        .iter()
        .map(|d| d.segment_id)
        .collect();
    assert_eq!(left, [lines[2].1]);
    assert_eq!(p.casting_plan_len().unwrap(), 1);
    // 主动重选只撤下这一章
    p.replace_casting_plan("\"Book\" ", SCOPE, Some(ids[2]))
        .unwrap();
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(!p.casting_chapter_finished(ids[2]).unwrap());
}

#[test]
fn text_edits_and_locks_reopen_only_their_chapter() {
    let (_d, p, lines) = open();
    p.create_casting_job("a", SCOPE).unwrap();
    for l in &lines {
        save(&p, *l);
        assert!(finish(&p, l.0));
    }
    let who = p
        .add_character("苏晴", Gender::Female, AgeGroup::Adult)
        .unwrap();
    p.set_segment_speaker(lines[1].1, who).unwrap();
    assert!(p.casting_chapter_finished(lines[0].0).unwrap());
    assert!(!p.casting_chapter_finished(lines[1].0).unwrap());
    p.update_segment_text(lines[2].1, "“改过了。”").unwrap();
    assert!(!p.casting_chapter_finished(lines[2].0).unwrap());
    assert_eq!(p.casting_redo_chapters().unwrap(), [lines[2].0]);
    assert_eq!(p.casting_chapter_plan_len(lines[2].0).unwrap(), 0);
}

/// 退回 v16 的样子：没有章级进度，草稿角色按名字全书唯一。
fn downgrade(p: Project, state: &str, cursor: Option<i64>) -> std::path::PathBuf {
    let path = p.path().to_path_buf();
    drop(p);
    let db = Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch(
        "DROP TABLE casting_person_local; DROP TABLE casting_person_hint; DROP TABLE casting_person;
         DROP TABLE casting_dossier; DROP TABLE casting_chapter_done;
         ALTER TABLE casting_draft DROP COLUMN person_id;
         CREATE TABLE old (name TEXT PRIMARY KEY, aliases_json TEXT NOT NULL DEFAULT '[]',
            gender TEXT NOT NULL, age TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
            first_seen_segment INTEGER, merge_into_json TEXT NOT NULL DEFAULT '[]');
         INSERT OR IGNORE INTO old SELECT name,aliases_json,gender,age,description,
            first_seen_segment,merge_into_json FROM casting_draft_character;
         DROP TABLE casting_draft_character; ALTER TABLE old RENAME TO casting_draft_character;
         UPDATE schema_version SET version=16;",
    )
    .unwrap();
    db.execute(
        "UPDATE casting_job SET state=?1,cursor_chapter=?2,cursor_batch=1",
        rusqlite::params![state, cursor],
    )
    .unwrap();
    path
}

#[test]
fn migrate_v16_job_keeps_finished_chapters() {
    for (state, kept) in [("Paused", 1), ("PendingReview", 3)] {
        let (_d, p, lines) = open();
        p.create_casting_job("a", SCOPE).unwrap();
        let count = if state == "Paused" { 2 } else { 3 };
        for l in &lines[..count] {
            save(&p, *l);
        }
        let path = downgrade(p, state, Some(lines[count - 1].0));
        let p = Project::open(&path).unwrap();
        assert_eq!(p.casting_drafts().unwrap().len(), kept, "{state}");
        assert_eq!(p.casting_plan_len().unwrap(), kept as u32);
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(p.casting_chapter_finished(l.0).unwrap(), i < kept);
        }
        // 判完的章引用的角色还在
        assert_eq!(p.casting_draft_characters().unwrap()[0].name, "林舟");
        let job = p.casting_job().unwrap().unwrap();
        assert_eq!(job.state.as_str(), state);
    }
}

#[test]
fn dossier_is_saved_once_and_respects_user_edits() {
    let (_d, p, lines) = open();
    let merged = Person {
        merged_into: Some(-1),
        ..person(-2, "小林")
    };
    let mut update = DossierUpdate {
        fingerprint: "一".into(),
        people: vec![person(-1, "林舟"), merged, person(-3, "执法者")],
        hints: vec![PersonHint {
            from: -3,
            into: -1,
            reason: "名字相近".into(),
            dismissed: false,
        }],
        locals: vec![PersonLocal {
            person_id: -1,
            chapter_id: lines[0].0,
            surface: "少年".into(),
        }],
    };
    p.save_dossier(&update).unwrap();
    assert_eq!(p.dossier_state().unwrap(), ("一".into(), 0));
    let people = p.people().unwrap();
    let id = |n: &str| people.iter().find(|x| x.name == n).unwrap().id;
    assert_eq!(people[1].merged_into, Some(id("林舟")));
    assert_eq!(p.person_locals().unwrap()[0].person_id, id("林舟"));
    // 用户拆开后，再次整理不会又并回去
    let split = Person {
        merged_into: None,
        locked: true,
        ..people[1].clone()
    };
    p.write_people(&[split]).unwrap();
    p.set_person_hint(&PersonHint {
        from: id("小林"),
        into: id("林舟"),
        reason: String::new(),
        dismissed: true,
    })
    .unwrap();
    update.people = vec![Person {
        merged_into: Some(id("林舟")),
        mentions: 9,
        ..people[1].clone()
    }];
    update.hints = vec![PersonHint {
        from: id("林舟"),
        into: id("小林"),
        reason: "又提一次".into(),
        dismissed: false,
    }];
    update.locals.clear();
    p.save_dossier(&update).unwrap();
    let again = p.people().unwrap();
    let small = again.iter().find(|x| x.name == "小林").unwrap();
    assert_eq!((small.merged_into, small.mentions), (None, 9));
    let pair = p.person_hints().unwrap();
    assert!(pair.iter().any(|h| h.dismissed));
    assert!(!pair.iter().any(|h| h.reason == "又提一次"));
}

#[test]
fn reset_keeps_user_edits_and_waits_for_the_job() {
    let (_d, p, _) = open();
    let mut edited = person(-2, "苏晴");
    edited.locked = true;
    p.write_people(&[person(-1, "林舟"), edited]).unwrap();
    p.create_casting_job("a", SCOPE).unwrap();
    assert!(matches!(p.reset_people(), Err(ProjectError::Busy(_))));
    p.discard_casting().unwrap();
    // 放弃任务不动档案
    assert_eq!(p.people().unwrap().len(), 2);
    p.reset_people().unwrap();
    let names: Vec<String> = p.people().unwrap().into_iter().map(|x| x.name).collect();
    assert_eq!(names, ["苏晴"]);
    assert_eq!(p.dossier_state().unwrap(), (String::new(), 1));
}

#[test]
fn affected_chapters_come_from_drafts_and_applied_lines() {
    let (_d, p, lines) = open();
    p.write_people(&[person(-1, "林舟")]).unwrap();
    let id = p.people().unwrap()[0].id;
    p.create_casting_job("a", SCOPE).unwrap();
    let at = BatchTarget {
        chapter_id: lines[1].0,
        epoch: p.chapter_casting_epoch(lines[1].0).unwrap(),
        next_batch: Some(1),
    };
    p.save_casting_batch(&[draft(lines[1].1, Some(id))], &[], at)
        .unwrap();
    assert_eq!(p.casting_drafts().unwrap()[0].person_id, Some(id));
    assert_eq!(p.chapters_of_people(&[id], &[]).unwrap(), [lines[1].0]);
    assert!(p.chapters_of_people(&[id + 1], &[]).unwrap().is_empty());
    p.update_casting_job(CastingState::Paused, None, None)
        .unwrap();
}
