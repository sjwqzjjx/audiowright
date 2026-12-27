// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复核风险：说话人先按别名归一再比较。

mod common;

use aw_casting::review_risks;
use aw_project::{
    AgeGroup, BatchTarget, CastingState, DraftCharacter, DraftLine, Emotion, Gender, Project,
    SegmentKind,
};

fn draft(segment_id: i64, speaker: &str) -> DraftLine {
    DraftLine {
        person_id: None,
        segment_id,
        speaker_name: Some(speaker.into()),
        emotion: Emotion::Neutral,
        intensity: 0.5,
        confidence: 0.95,
        rule_candidate: None,
        batch_no: 0,
    }
}

/// 后续批把“小林”并成“林舟”的别名后，同一段里“林舟 / 小林”是同一个人，
/// 不该报“同段换人”，也不该把“小林”算成“只出现一次”。
#[test]
fn alias_of_same_character_is_not_a_speaker_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::book_from_text(
        dir.path(),
        "第一章 开始\n\n林舟说：“走吧。”他又说：“快一点。”\n\n苏晴说：“等等我。”\n\n林舟说：“好。”\n",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let ids: Vec<i64> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert_eq!(ids.len(), 4);
    let roles = ["林舟", "苏晴"].map(|name| DraftCharacter {
        person_id: None,
        name: name.into(),
        aliases: if name == "林舟" {
            vec!["小林".into()]
        } else {
            vec![]
        },
        gender: Gender::Male,
        age: AgeGroup::Young,
        description: String::new(),
        first_seen_segment: None,
        merge_into: vec![],
    });
    p.create_casting_job("fake", r#""Book""#).unwrap();
    let mut lines = vec![
        draft(ids[0], "林舟"),
        draft(ids[1], "小林"),
        draft(ids[2], "苏晴"),
        draft(ids[3], "林舟"),
    ];
    // 带说话标签的句子：标签与判定是同一人的不同叫法，也不算冲突
    lines[3].rule_candidate = Some("小林".into());
    lines[3].speaker_name = Some("林舟".into());
    // 苏晴只说一句，带上标签，免得报正常的“只出现一次”
    lines[2].rule_candidate = Some("苏晴".into());
    let at = BatchTarget {
        chapter_id: ch,
        epoch: p.chapter_casting_epoch(ch).unwrap(),
        next_batch: Some(1),
    };
    assert!(p.save_casting_batch(&lines, &roles, at).unwrap());
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    let risks = review_risks(&p).unwrap();
    assert!(risks.is_empty(), "{risks:#?}");
}

/// 路人插话、标签截错字不必逐条确认；标签写明是另一个人的要排在前面。
#[test]
fn only_what_changes_the_result_is_recommended() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::book_from_text(
        dir.path(),
        "第一章 开始\n\n林舟怒骂：“走吧。”\n\n苏晴说：“等等我。”\n\n人群里有人喊：“快跑啊！”\n",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let segments = p.segments(ch, 0, 100).unwrap();
    let ids: Vec<i64> = segments
        .iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert_eq!(ids.len(), 3);
    let roles = ["林舟", "苏晴"].map(|name| DraftCharacter {
        person_id: None,
        name: name.into(),
        aliases: vec![],
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        first_seen_segment: None,
        merge_into: vec![],
    });
    p.create_casting_job("fake", r#""Book""#).unwrap();
    let mut lines = vec![
        draft(ids[0], "林舟"),
        draft(ids[1], "林舟"),
        draft(ids[2], ""),
    ];
    lines[0].rule_candidate = Some("林舟怒".into());
    lines[1].rule_candidate = Some("苏晴".into());
    lines[2].speaker_name = None;
    let at = BatchTarget {
        chapter_id: ch,
        epoch: p.chapter_casting_epoch(ch).unwrap(),
        next_batch: Some(1),
    };
    assert!(p.save_casting_batch(&lines, &roles, at).unwrap());
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
    let risks = review_risks(&p).unwrap();
    let seen: Vec<_> = risks
        .iter()
        .map(|r| (r.segment_ids[0], r.minor, r.suggestion.as_deref()))
        .collect();
    assert_eq!(seen, [(ids[1], false, Some("苏晴")), (ids[2], true, None)]);
}
