// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用：拒绝新角色、接受合并、自动分配声音；按规则候选批量改。

mod common;

use std::collections::HashMap;
use std::sync::Arc;

use aw_casting::{
    AssignContext, CastingConfig, CastingError, CastingRunner, CastingScope, NewCharacter,
    RenameOutcome, ReviewDecision, apply_review, apply_review_with_corrections, builtin_voices,
    check_new_character, rename_character, same_rule_pattern_segments, segment_rule_candidate,
};
use aw_cloud::LlmJsonRequest;
use aw_project::{AgeGroup, Gender, Project, SegmentKind};
use aw_text::Lang;
use common::{FakeLlm, events, wait_terminal};

/// 8 句台词按“林舟、苏晴、小林、苏晴”循环判定；“小林”是林舟的别名却单独成角，
/// “路人”第 1 步列了但从不说话。
fn cast(dir: &std::path::Path) -> std::path::PathBuf {
    cast_with(
        dir,
        &["林舟", "苏晴", "小林", "路人"],
        &["林舟", "苏晴", "小林", "苏晴"],
    )
}

fn cast_with(
    dir: &std::path::Path,
    roster: &'static [&'static str],
    said: &'static [&'static str],
) -> std::path::PathBuf {
    let path = common::make_book(dir, 1, 8);
    cast_book(&path, roster, said);
    path
}

fn cast_book(
    path: &std::path::Path,
    roster: &'static [&'static str],
    said: &'static [&'static str],
) {
    let llm = FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req: &LlmJsonRequest| {
        if req.schema_json.contains("\"characters\"") {
            return Ok(common::roster_json(roster));
        }
        let n = req
            .schema_json
            .split("\"minItems\":")
            .nth(1)
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let names: Vec<&str> = said.iter().copied().cycle().take(n).collect();
        Ok(common::lines_json(&names))
    }));
    let (listener, rx) = events();
    let _r = CastingRunner::start(
        path,
        CastingScope::Book,
        Arc::new(llm),
        "fake",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    wait_terminal(&rx);
}

fn ctx() -> AssignContext<'static> {
    AssignContext {
        lang: Lang::Zh,
        narrator_voice: Some("qwen3:vivian"),
        local_only: false,
        catalog: builtin_voices(),
    }
}

#[test]
fn apply_review_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast(dir.path());
    let p = Project::open(&path).unwrap();
    let decision = ReviewDecision {
        rejected_characters: vec![],
        accepted_merges: vec![("小林".into(), "林舟".into())],
        ..Default::default()
    };
    let stats = apply_review(&p, &decision, &ctx()).unwrap();
    assert_eq!(
        stats.created, 2,
        "林舟、苏晴；路人没有台词不建，小林并进林舟"
    );
    let chars = p.characters().unwrap();
    let lin = chars.iter().find(|c| c.name == "林舟").unwrap();
    assert_eq!(lin.line_count, 4);
    assert!(lin.aliases.contains(&"小林".to_string()));
    assert!(chars.iter().all(|c| c.name != "路人" && c.name != "小林"));
    let su = chars.iter().find(|c| c.name == "苏晴").unwrap();
    assert!(lin.voice_id.is_some() && su.voice_id.is_some());
    assert_ne!(lin.voice_id, su.voice_id);
    assert_eq!(stats.voices_assigned, 2);
    assert!(p.casting_job().unwrap().is_none());
}

#[test]
fn rejected_character_lines_keep_speaker() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast(dir.path());
    let p = Project::open(&path).unwrap();
    let narrator = p.characters().unwrap()[0].id;
    let decision = ReviewDecision {
        rejected_characters: vec!["小林".into()],
        accepted_merges: vec![],
        ..Default::default()
    };
    apply_review(&p, &decision, &ctx()).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let d: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect();
    assert_eq!(
        d[2].character_id,
        Some(narrator),
        "被拒绝的角色的台词说话人不变"
    );
    assert!(p.characters().unwrap().iter().all(|c| c.name != "小林"));
}

#[test]
fn apply_before_review_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 1, 2);
    let p = Project::open(&path).unwrap();
    let err = apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap_err();
    assert!(matches!(err, CastingError::NotReviewable), "{err:?}");
    p.create_casting_job("fake", "{}").unwrap();
    assert!(matches!(
        apply_review(&p, &ReviewDecision::default(), &ctx()),
        Err(CastingError::NotReviewable)
    ));
}

#[test]
fn rule_pattern_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 1, 4);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let d: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect();
    assert_eq!(
        segment_rule_candidate(&p, d[0].id).unwrap().as_deref(),
        Some("林舟")
    );
    assert_eq!(
        segment_rule_candidate(&p, d[1].id).unwrap().as_deref(),
        Some("苏晴")
    );
    let ids = same_rule_pattern_segments(&p, ch, "林舟").unwrap();
    assert_eq!(ids, vec![d[0].id, d[2].id]);
    assert!(
        same_rule_pattern_segments(&p, ch, "无名")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cyclic_merges_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast(dir.path());
    let p = Project::open(&path).unwrap();
    let decision = ReviewDecision {
        rejected_characters: vec![],
        accepted_merges: vec![
            ("小林".into(), "林舟".into()),
            ("林舟".into(), "小林".into()),
        ],
        ..Default::default()
    };
    let err = apply_review(&p, &decision, &ctx()).unwrap_err();
    assert!(
        matches!(
            err,
            CastingError::Project(aw_project::ProjectError::Invalid(_))
        ),
        "{err:?}"
    );
    assert!(p.casting_job().unwrap().is_some(), "没有应用，任务还在");
}

#[test]
fn reserved_names_from_llm_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast_with(dir.path(), &["林舟", "旁白", "未知"], &["林舟", "未知"]);
    let p = Project::open(&path).unwrap();
    let review = aw_casting::review(&p).unwrap();
    assert!(
        review
            .characters
            .iter()
            .all(|c| c.name != "旁白" && c.name != "未知"),
        "{:?}",
        review.characters
    );
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    let narrators = p
        .characters()
        .unwrap()
        .iter()
        .filter(|c| c.name == "旁白")
        .count();
    assert_eq!(narrators, 1, "不建第二个旁白");
}

#[test]
fn conflicting_merges_fail_in_both_orders_and_leave_review_intact() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&cast(dir.path())).unwrap();
    let before = p.casting_drafts().unwrap();
    let mut decision = ReviewDecision {
        accepted_merges: vec![
            ("小林".into(), "林舟".into()),
            ("小林".into(), "苏晴".into()),
        ],
        ..Default::default()
    };
    for _ in 0..2 {
        let err = apply_review(&p, &decision, &ctx()).unwrap_err();
        assert!(err.to_string().contains("多个合并目标"));
        decision.accepted_merges.reverse();
    }
    decision.accepted_merges.pop();
    decision.rejected_characters.push("林舟".into());
    assert!(apply_review(&p, &decision, &ctx()).is_err());
    assert_eq!(p.casting_drafts().unwrap(), before);
    assert_eq!(p.characters().unwrap().len(), 1);
}

#[test]
fn merge_chain_keeps_every_name_and_alias_at_the_final_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 1, 2);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    let characters =
        [("小林", "林哥"), ("林先生", "林总"), ("林舟", "阿舟")].map(|(name, alias)| {
            aw_project::DraftCharacter {
                person_id: None,
                name: name.into(),
                aliases: vec![alias.into()],
                gender: aw_project::Gender::Unknown,
                age: aw_project::AgeGroup::Unknown,
                description: String::new(),
                first_seen_segment: None,
                merge_into: vec![],
            }
        });
    p.create_casting_job("fake", r#""Book""#).unwrap();
    p.save_casting_batch(
        &[aw_project::DraftLine {
            person_id: None,
            segment_id: id,
            speaker_name: Some("小林".into()),
            emotion: aw_project::Emotion::Neutral,
            intensity: 0.5,
            confidence: 0.9,
            rule_candidate: None,
            batch_no: 0,
        }],
        &characters,
        aw_project::BatchTarget {
            chapter_id: ch,
            epoch: p.chapter_casting_epoch(ch).unwrap(),
            next_batch: Some(1),
        },
    )
    .unwrap();
    p.update_casting_job(aw_project::CastingState::PendingReview, None, None)
        .unwrap();
    let decision = ReviewDecision {
        accepted_merges: vec![
            ("林先生".into(), "林舟".into()),
            ("小林".into(), "林先生".into()),
        ],
        ..Default::default()
    };
    assert_eq!(apply_review(&p, &decision, &ctx()).unwrap().created, 1);
    let lin = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "林舟")
        .unwrap();
    assert_eq!(p.segment(id).unwrap().character_id, Some(lin.id));
    assert_eq!(lin.aliases.len(), 5);
    for name in ["小林", "林哥", "林先生", "林总", "阿舟"] {
        assert!(lin.aliases.iter().any(|s| s == name), "{name}");
    }
}

#[test]
fn unknown_and_rejected_preserve_performance_and_require_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast_with(dir.path(), &["林舟"], &["未知", "林舟"]);
    let p = Project::open(&path).unwrap();
    let drafts = p.casting_drafts().unwrap();
    assert!(drafts.iter().any(|d| d.speaker_name.is_none()));
    assert!(drafts.iter().any(|d| d.speaker_name.is_some()));
    let narrator = p.characters().unwrap()[0].id;
    for d in &drafts {
        p.set_segment_emotion(d.segment_id, aw_project::Emotion::Sad, 0.7)
            .unwrap();
    }
    let decision = ReviewDecision {
        rejected_characters: vec!["林舟".into()],
        ..Default::default()
    };
    let stats = apply_review(&p, &decision, &ctx()).unwrap();
    assert_eq!((stats.created, stats.updated_segments), (0, 0));
    for d in drafts {
        let s = p.segment(d.segment_id).unwrap();
        assert_eq!(s.character_id, Some(narrator));
        assert_eq!(
            (s.emotion, s.intensity),
            (Some(aw_project::Emotion::Sad), Some(0.7))
        );
        assert_eq!(s.confidence, 0.0);
        assert!(!s.speaker_locked);
    }
}

#[test]
fn manual_locks_after_inference_exclude_drafts_and_empty_roles() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&cast(dir.path())).unwrap();
    let narrator = p.characters().unwrap()[0].id;
    let mut locked = vec![];
    for d in p.casting_drafts().unwrap() {
        if d.speaker_name.as_deref() == Some("小林") {
            p.set_segment_speaker(d.segment_id, narrator).unwrap();
            locked.push(d.segment_id);
        }
    }
    assert!(!locked.is_empty());
    assert!(
        p.casting_drafts()
            .unwrap()
            .iter()
            .all(|d| !locked.contains(&d.segment_id))
    );
    let stats = apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    assert_eq!(stats.created, 2);
    assert!(p.characters().unwrap().iter().all(|c| c.name != "小林"));
    for id in locked {
        let s = p.segment(id).unwrap();
        assert!(s.speaker_locked);
        assert_eq!(s.character_id, Some(narrator));
    }
}

/// 标签与台词是不同的句子。改标签后原章不能应用，补跑只请求改过的章。
#[test]
fn changed_speaker_tag_requires_recast_before_applying() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 2, 4);
    let run = |resume, who: &'static [&'static str]| {
        let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(common::auto_responder(who)));
        let (listener, rx) = events();
        let _runner = if resume {
            CastingRunner::resume(
                &path,
                llm.clone(),
                "fake",
                listener,
                CastingConfig::default(),
            )
        } else {
            CastingRunner::start(
                &path,
                CastingScope::Book,
                llm.clone(),
                "fake",
                listener,
                CastingConfig::default(),
            )
        }
        .unwrap();
        assert!(matches!(
            wait_terminal(&rx).last(),
            Some(aw_casting::CastingEvent::ReadyForReview { .. })
        ));
        llm.requests()
    };
    assert_eq!(run(false, &["林舟", "苏晴"]).len(), 4);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let segments = p.segments(ch, 0, 100).unwrap();
    let tag = segments
        .iter()
        .find(|s| s.text_raw.contains("林舟说"))
        .unwrap();
    let line = segments
        .iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    p.update_segment_text(tag.id, "苏晴说：").unwrap();
    drop(p);
    let p = Project::open(&path).unwrap();
    assert!(apply_review(&p, &ReviewDecision::default(), &ctx()).is_err());
    assert_eq!(p.segment(line.id).unwrap().character_id, line.character_id);
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch]);
    let other = p.casting_drafts().unwrap();
    assert_eq!(other.len(), 4);
    assert!(
        other
            .iter()
            .all(|d| p.segment(d.segment_id).unwrap().chapter_id != ch)
    );
    let requests = run(true, &["苏晴", "林舟"]);
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| !r.user.contains("第1章第")));
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    let fresh = p.casting_drafts().unwrap();
    assert!(other.iter().all(|d| fresh.contains(d)));
    let llm = Arc::new(FakeLlm::scripted(vec![]));
    let (listener, _) = events();
    let result = CastingRunner::resume(
        &path,
        llm.clone(),
        "fake",
        listener,
        CastingConfig::default(),
    );
    assert!(matches!(result, Err(CastingError::NothingToResume)));
    assert!(llm.requests().is_empty());
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    let su = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "苏晴")
        .unwrap();
    assert_eq!(p.segment(line.id).unwrap().character_id, Some(su.id));
}

#[test]
fn corrections_validate_draft_and_role_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&cast(dir.path())).unwrap();
    let drafts = p.casting_drafts().unwrap();
    let id = drafts[0].segment_id;
    let before = p.segment(id).unwrap();
    for (bad_id, name) in [(i64::MAX, "苏晴"), (drafts[1].segment_id, "不存在")] {
        let corrections = HashMap::from([(id, "苏晴".into()), (bad_id, name.into())]);
        assert!(
            apply_review_with_corrections(&p, &ReviewDecision::default(), &ctx(), &corrections)
                .is_err()
        );
        assert_eq!(p.segment(id).unwrap(), before);
        assert_eq!(p.casting_drafts().unwrap(), drafts);
        assert_eq!(p.characters().unwrap().len(), 1);
    }
    let corrections = HashMap::from([(id, "苏晴".into())]);
    let reject = ReviewDecision {
        rejected_characters: vec!["苏晴".into()],
        ..Default::default()
    };
    assert!(apply_review_with_corrections(&p, &reject, &ctx(), &corrections).is_err());
    p.set_segment_speaker(id, before.character_id.unwrap())
        .unwrap();
    assert!(
        apply_review_with_corrections(&p, &ReviewDecision::default(), &ctx(), &corrections)
            .is_err()
    );
    assert!(p.casting_job().unwrap().is_some());
}

/// 审核时自己加的角色：用到的建好、配声音并锁定台词，没用到的不建。
#[test]
fn added_character_is_created_only_when_used() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&cast(dir.path())).unwrap();
    let id = p.casting_drafts().unwrap()[0].segment_id;
    let new = |name: &str| NewCharacter {
        name: name.into(),
        gender: Gender::Female,
        age: AgeGroup::Adult,
    };
    let decision = ReviewDecision {
        added_characters: vec![new("系统"), new("没用到")],
        ..Default::default()
    };
    let corrections = HashMap::from([(id, "系统".into())]);
    apply_review_with_corrections(&p, &decision, &ctx(), &corrections).unwrap();
    let all = p.characters().unwrap();
    let system = all.iter().find(|c| c.name == "系统").unwrap();
    assert_eq!(system.gender, Gender::Female);
    assert_eq!(system.age, AgeGroup::Adult);
    assert_eq!(system.line_count, 1);
    assert!(system.voice_id.is_some());
    assert!(!all.iter().any(|c| c.name == "没用到"));
    let line = p.segment(id).unwrap();
    assert_eq!(line.character_id, Some(system.id));
    assert!(line.speaker_locked);
}

/// 名字为空、保留或与已有角色及别名重复时说明原因，应用时也不会写入。
#[test]
fn added_character_name_must_be_unambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&cast(dir.path())).unwrap();
    assert_eq!(check_new_character(&p, " 系统 ").unwrap(), "系统");
    let long = "长".repeat(31);
    for bad in [
        "",
        "  ",
        "旁白",
        "未知",
        "苏晴",
        " 苏 晴",
        "系统〔1-0〕",
        &long,
    ] {
        assert!(check_new_character(&p, bad).is_err(), "{bad}");
    }
    let id = p.casting_drafts().unwrap()[0].segment_id;
    let decision = ReviewDecision {
        added_characters: vec![NewCharacter {
            name: "苏晴".into(),
            gender: Gender::Unknown,
            age: AgeGroup::Unknown,
        }],
        ..Default::default()
    };
    let corrections = HashMap::from([(id, "苏晴".into())]);
    assert!(apply_review_with_corrections(&p, &decision, &ctx(), &corrections).is_err());
    assert_eq!(p.characters().unwrap().len(), 1);
    assert!(p.casting_job().unwrap().is_some());
}

#[test]
fn corrected_speaker_is_certain_and_survives_another_cast() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast(dir.path());
    let p = Project::open(&path).unwrap();
    let draft = p
        .casting_drafts()
        .unwrap()
        .into_iter()
        .find(|d| d.speaker_name.as_deref() == Some("林舟"))
        .unwrap();
    let id = draft.segment_id;
    let corrections = HashMap::from([(id, "苏晴".into())]);
    apply_review_with_corrections(&p, &ReviewDecision::default(), &ctx(), &corrections).unwrap();
    let su = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "苏晴")
        .unwrap();
    let check = || {
        let s = p.segment(id).unwrap();
        assert_eq!(s.character_id, Some(su.id));
        assert_eq!(s.confidence, 1.0);
        assert!(s.speaker_locked);
    };
    check();
    let (listener, rx) = events();
    let llm = FakeLlm::scripted(vec![]).with_fallback(common::auto_responder(&["林舟"]));
    let _runner = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(llm),
        "fake",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    wait_terminal(&rx);
    assert!(
        p.casting_drafts()
            .unwrap()
            .iter()
            .all(|d| d.segment_id != id)
    );
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    check();
}

/// 改名后旧名字是别名：再选角时模型仍说旧名字，也归到同一个角色，不会又冒出来。
#[test]
fn renamed_character_is_recognised_by_its_old_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = cast_with(dir.path(), &["陈令"], &["陈令"]);
    let p = Project::open(&path).unwrap();
    assert!(
        rename_character(&p, 1, "陈伶").is_err(),
        "审核没结束不能改名"
    );
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    let id = p
        .characters()
        .unwrap()
        .iter()
        .find(|c| c.name == "陈令")
        .unwrap()
        .id;
    let other = p
        .add_character("苏晴", Gender::Female, AgeGroup::Adult)
        .unwrap();
    for bad in ["", "旁白", "甲\n乙"] {
        assert!(rename_character(&p, id, bad).is_err(), "{bad}");
    }
    assert_eq!(
        rename_character(&p, id, "苏晴").unwrap(),
        RenameOutcome::Taken {
            character_id: other,
            name: "苏晴".into()
        }
    );
    assert_eq!(
        rename_character(&p, id, "陈伶").unwrap(),
        RenameOutcome::Renamed
    );
    assert!(
        matches!(rename_character(&p, other, "陈令").unwrap(), RenameOutcome::Taken { character_id, .. } if character_id == id),
        "别名也算占用"
    );
    assert!(p.casting_draft_characters().unwrap().is_empty());
    drop(p);

    cast_book(&path, &["陈令"], &["陈令"]);
    let again = Project::open(&path).unwrap();
    assert!(
        again
            .casting_draft_characters()
            .unwrap()
            .iter()
            .all(|d| d.name != "陈令"),
        "旧名字又成了新角色"
    );
}
