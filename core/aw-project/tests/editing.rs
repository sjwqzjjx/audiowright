// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;
use aw_project::{AgeGroup, Emotion, Gender, Performance, Project, ReadyInfo, SegmentKind};
const BOOK: &str =
    "第一章 开始\n\n城门开了。大家来了。\n\n林舟说：“走吧。”\n\n苏晴说：“好吧。”\n\n风停了。";
fn replay(p: &Project, redo: bool) {
    p.replay_edit(p.edit_revision().unwrap(), redo).unwrap();
}
#[test]
fn split_insert_join_delete_and_reopen() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let last = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    let old = p.text_identity(last).unwrap();
    p.save_scene(last, "城门", "上午", "林舟", true).unwrap();
    let sc = p.scenes(ch).unwrap()[0].id;
    assert!(p.merge_scene(sc).is_err());
    assert!(p.remove_sentence(last, false).is_err());
    p.save_anchor(None, "门响", last, last, Some(1), Some(2))
        .unwrap();
    let split = p.update_segment_text(last, "风停了。雨停了。").unwrap();
    assert_eq!(split.len(), 2);
    let (a, b) = (split[0].id, split[1].id);
    assert_eq!(p.text_identity(a).unwrap().uid, old.uid);
    assert_ne!(p.text_identity(b).unwrap().uid, old.uid);
    assert_eq!(p.text_identity(b).unwrap().paragraph, old.paragraph);
    assert_eq!(p.text_identity(a).unwrap().version, 2);
    let anchor = &p.anchors(ch).unwrap()[0];
    assert!(anchor.degraded);
    assert_eq!((anchor.start, anchor.end), (Some(a), Some(b)));
    let inserted = p.insert_paragraph(a, "有人走来。").unwrap();
    assert_ne!(p.text_identity(inserted).unwrap().paragraph, old.paragraph);
    assert_eq!(p.scene_boundaries(ch).unwrap(), [a]);
    p.remove_sentence(b, true).unwrap();
    assert_eq!(p.anchors(ch).unwrap()[0].end, Some(a));
    replay(&p, false);
    p.remove_sentence(b, false).unwrap();
    assert_eq!(p.anchors(ch).unwrap()[0].end, None);
    drop(p);
    let p = Project::open(&path).unwrap();
    replay(&p, false);
    assert_eq!(p.anchors(ch).unwrap()[0].end, Some(b));
    replay(&p, true);
    replay(&p, false);
    replay(&p, false);
    replay(&p, false);
    assert_eq!(p.text_identity(last).unwrap().uid, old.uid);
    assert_eq!(p.anchors(ch).unwrap()[0].end_offset, Some(2));
    assert_eq!(p.segment(last).unwrap().text_raw, "风停了。");
    assert_eq!(p.scenes(ch).unwrap()[0].id, sc);
}
#[test]
fn undo_restores_audio_without_reverting_consent_or_billing() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let id = p
        .segments(p.chapters().unwrap()[0].id, 0, 100)
        .unwrap()
        .pop()
        .unwrap()
        .id;
    let info = ReadyInfo {
        render_key: Some("0123456789".into()),
        model_id: None,
        model_profile: None,
        duration_ms: 200,
    };
    let rev = p.candidate(id).unwrap().rev;
    assert!(p.mark_ready(id, rev, &info).unwrap());
    p.set_spoken_text(id, "手工").unwrap();
    let before = p.edit_revision().unwrap();
    p.update_segment_text(id, "换行。").unwrap();
    p.add_cloud_spent(123).unwrap();
    p.set_casting_consent_host(Some("local")).unwrap();
    assert!(p.replay_edit(before, false).is_err());
    replay(&p, false);
    assert_eq!(p.segment(id).unwrap().text_spoken, "手工");
    replay(&p, false);
    assert_eq!(p.candidate(id).unwrap().render_key, info.render_key);
    assert!(!p.mark_ready(id, rev, &info).unwrap());
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 123);
    assert_eq!(p.casting_consent_host().unwrap().as_deref(), Some("local"));
    p.set_spoken_text(id, "新分支").unwrap();
    assert!(p.edit_status().unwrap().redo.is_none());
}
#[test]
fn readings_and_performance_use_actual_changes() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    let role = p
        .add_character("林舟", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    assert_eq!(
        p.change_reading(None, "走吧", Some("离开"), true, None)
            .unwrap(),
        1
    );
    assert!(p.reading_rules().unwrap().is_empty());
    p.change_reading(None, "走吧", Some("离开"), false, None)
        .unwrap();
    p.change_reading(Some(role), "走吧", Some("走啦"), false, None)
        .unwrap();
    assert!(p.segment(id).unwrap().text_spoken.contains("离开"));
    p.set_segment_speaker(id, role).unwrap();
    assert!(p.segment(id).unwrap().text_spoken.contains("走啦"));
    p.set_spoken_text(id, "手动").unwrap();
    assert_eq!(
        p.change_reading(Some(role), "走吧", Some("出发"), false, None)
            .unwrap(),
        0
    );
    p.reset_spoken(id).unwrap();
    assert!(p.segment(id).unwrap().text_spoken.contains("出发"));
    p.set_segment_emotion(id, Emotion::Angry, 0.55).unwrap();
    assert_eq!(
        p.set_performance(id, id, Some(role), Performance::Dramatic)
            .unwrap(),
        1
    );
    let rev = p.candidate(id).unwrap().rev;
    assert_eq!(
        p.set_performance(id, id, None, Performance::Dramatic)
            .unwrap(),
        0
    );
    assert_eq!(p.candidate(id).unwrap().rev, rev);
    replay(&p, false);
    assert_eq!(p.segment(id).unwrap().intensity, Some(0.55));
    assert!(p.text_identity(id).unwrap().emotion_locked);
    replay(&p, true);
    assert!(p.segment(id).unwrap().intensity.unwrap() > 0.7);
}

#[test]
fn range_swap_obeys_locks_and_revision_and_undo() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(
        d.path(),
        "第一章 酒吧\n甲说：“你好。”\n乙说：“好。”\n甲说：“再见。”\n乙说：“再见。”",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let ids: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert_eq!(ids.len(), 4);
    let a = p
        .add_character("甲", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    let b = p
        .add_character("乙", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    for (i, &id) in ids.iter().enumerate() {
        p.set_segment_speaker(id, if i % 2 == 0 { a } else { b })
            .unwrap();
        p.set_edit_locks(id, i == 1, false).unwrap();
    }
    let before = p.edit_revision().unwrap();
    assert_eq!(
        p.swap_speakers(ids[0], ids[2], a, b, true, Some(before))
            .unwrap(),
        2
    );
    p.set_spoken_text(ids[2], "读法").unwrap();
    assert!(
        p.swap_speakers(ids[0], ids[2], a, b, false, Some(before))
            .is_err()
    );
    let speakers = || {
        ids.iter()
            .map(|&id| p.segment(id).unwrap().character_id.unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(speakers(), [a, b, a, b]);
    let rev = p.edit_revision().unwrap();
    assert_eq!(
        p.swap_speakers(ids[0], ids[2], a, b, false, Some(rev))
            .unwrap(),
        2
    );
    assert_eq!(speakers(), [b, b, b, b]);
    assert!(p.segment(ids[2]).unwrap().speaker_locked);
    replay(&p, false);
    assert_eq!(speakers(), [a, b, a, b]);
    assert!(!p.segment(ids[2]).unwrap().speaker_locked);
    replay(&p, true);
    assert_eq!(p.segment(ids[2]).unwrap().text_spoken, "读法");
}

#[test]
fn manual_split_reused_id_and_undone_scene_invalidate_stale_work() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    let items = p.update_segment_text(id, "风停了\n雨还在下").unwrap();
    assert_eq!(items.len(), 2);
    let last = items[1].id;
    p.save_scene(last, "街上", "", "", false).unwrap();
    let epoch = p.chapter_casting_epoch(ch).unwrap();
    replay(&p, false);
    assert!(p.scene_boundaries(ch).unwrap().is_empty());
    assert!(p.chapter_casting_epoch(ch).unwrap() > epoch);
    for i in 0..5 {
        p.set_spoken_text(last, &format!("雨{i}")).unwrap();
    }
    let rev = p.candidate(last).unwrap().rev;
    p.remove_sentence(last, false).unwrap();
    drop(p);
    let p = Project::open(&path).unwrap();
    let inserted = p
        .insert_paragraph(items[0].id, "多年以前，雨停了。")
        .unwrap();
    assert_eq!(inserted, last);
    assert!(p.candidate(inserted).unwrap().rev > rev);
    assert!(p.scene_candidates(ch).unwrap().contains(&inserted));
    assert!(p.scene_boundaries(ch).unwrap().is_empty());
}

#[test]
fn v10_migration_preserves_manual_reading_and_lock() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    drop(p);
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute(
        "UPDATE segment SET speaker_locked=1,spoken_override=1,text_spoken='原有读法' WHERE id=?1",
        [id],
    )
    .unwrap();
    db.execute_batch("DROP INDEX segment_text_uid;
        DROP TRIGGER remember_deleted_rev; DROP TRIGGER review_changed; DROP TRIGGER review_started;
        DROP TABLE history_audio; DROP TABLE edit_delta; DROP TABLE edit_log; DROP TABLE edit_state;
        DROP TABLE revision_floor; DROP TABLE review_state; DROP TABLE cloud_charge; DROP TABLE anchor; DROP TABLE scene; DROP TABLE voice_rule;
        DROP TABLE casting_batch_plan; DROP TABLE casting_result_cache;
        UPDATE schema_version SET version=10;").unwrap();
    for col in [
        "text_uid",
        "para_uid",
        "text_version",
        "emotion_locked",
        "performance",
        "base_intensity",
        "speaker_source",
        "emotion_source",
    ] {
        db.execute_batch(&format!("ALTER TABLE segment DROP COLUMN {col}"))
            .unwrap();
    }
    drop(db);
    let p = Project::open(&path).unwrap();
    let identity = p.text_identity(id).unwrap();
    assert_eq!(identity.speaker_source, "manual");
    assert_eq!(p.segment(id).unwrap().text_spoken, "原有读法");
    assert_eq!(p.edit_revision().unwrap(), 0);
    drop(p);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.text_identity(id).unwrap().uid, identity.uid);
}

#[test]
fn v11_early_project_retains_history_after_billing_upgrade() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    let uid = p.text_identity(id).unwrap().uid;
    let spoken = p.segment(id).unwrap().text_spoken;
    p.set_spoken_text(id, "历史版本").unwrap();
    drop(p);
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch("DROP TRIGGER remember_deleted_rev; DROP TRIGGER review_changed; DROP TRIGGER review_started;
        DROP TABLE revision_floor; DROP TABLE review_state; DROP TABLE cloud_charge;
        UPDATE schema_version SET version=11;").unwrap();
    drop(db);
    let p = Project::open(&path).unwrap();
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    assert_eq!(p.review_version().unwrap(), 1);
    replay(&p, false);
    assert_eq!(p.segment(id).unwrap().text_spoken, spoken);
    assert_eq!(p.text_identity(id).unwrap().uid, uid);
}
