// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用：拒绝新角色、接受合并、自动分配声音；按规则候选批量改。

mod common;

use std::sync::Arc;

use aw_casting::{
    AssignContext, CastingConfig, CastingError, CastingRunner, CastingScope, ReviewDecision,
    apply_review, builtin_voices, same_rule_pattern_segments, segment_rule_candidate,
};
use aw_cloud::LlmJsonRequest;
use aw_project::{Project, SegmentKind};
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
        &path,
        CastingScope::Book,
        Arc::new(llm),
        "fake",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    wait_terminal(&rx);
    path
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
