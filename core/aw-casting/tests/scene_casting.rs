// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 走公开分批、选角和项目任务入口，同时检查请求内容、次数与最终落库结果。

mod common;

use std::sync::Arc;

use aw_casting::{
    BatchOutcome, CastingConfig, CastingEvent, CastingRunner, CastingScope, Roster, cast_batch,
    eval::rebuild_lines, make_batches, parse_roster, rule_hints, unknown_speaker,
};
use aw_project::{Project, SegmentKind};
use aw_text::Lang;
use common::{FakeLlm, book_from_text, events, lines_json, roster_json, wait_terminal};
use serde_json::{Value, json};

const EXCHANGE: &[&str] = &["“走吗？”", "“走。”", "“等一下。”", "“怎么了？”"];
const PAIR: &[&str] = &["林舟", "苏晴"];

fn compact(first: &str, confidence: f32) -> String {
    json!({"lines": [
        {"s":first, "e":"neutral", "i":0.25, "c":confidence},
        {"s":"林舟", "e":"neutral", "i":0.5, "c":0.96}
    ]})
    .to_string()
}

fn after_pair(replies: impl IntoIterator<Item = String>) -> FakeLlm {
    FakeLlm::scripted(
        [roster_json(PAIR), lines_json(PAIR)]
            .into_iter()
            .chain(replies)
            .map(Ok)
            .collect(),
    )
}

async fn second_batch(llm: &FakeLlm, text: &[&str], limit: usize) -> (BatchOutcome, Roster) {
    let lines = rebuild_lines(text);
    let hints = rule_hints(&lines, Lang::Zh);
    let batches = make_batches(1, &lines, limit, 10);
    assert_eq!(batches.len(), 2);
    let mut roster = Roster::default();
    let mut results = vec![];
    for b in &batches {
        let slice = &hints[b.start..b.start + b.lines.len()];
        results.push(
            cast_batch(llm, Lang::Zh, b, slice, &mut roster)
                .await
                .unwrap(),
        );
    }
    (results.pop().unwrap(), roster)
}

#[tokio::test]
async fn stable_pair_needs_only_one_compact_request_in_second_batch() {
    let llm = after_pair([compact("苏晴", 0.8)]);
    let (out, roster) = second_batch(&llm, EXCHANGE, 2).await;
    let reqs = llm.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[2].schema_name, "casting_lines");
    let schema: Value = serde_json::from_str(&reqs[2].schema_json).unwrap();
    let row = &schema["properties"]["lines"]["items"];
    assert_eq!(row["required"], json!(["s", "e", "i", "c"]));
    assert!(
        row["properties"]["s"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("[新角色]"))
    );
    for name in PAIR {
        assert!(reqs[2].user.contains(&format!("前批推测 {name}")));
    }
    assert!(out.found.is_empty());
    assert_eq!(roster.entries().len(), 2);
    let first = out.lines[0].as_ref().unwrap();
    assert_eq!(first.speaker.as_deref(), Some("苏晴"));
    assert_eq!((first.intensity, first.confidence), (0.25, 0.8));
    assert_eq!(
        out.lines[1].as_ref().unwrap().speaker.as_deref(),
        Some("林舟")
    );
}

#[tokio::test]
async fn uncertain_new_unknown_or_malformed_fast_reply_recasts_entire_batch() {
    for reply in [
        compact("苏晴", 0.79),
        compact("[新角色]", 0.99),
        compact(unknown_speaker(Lang::Zh), 0.99),
        r#"{"lines":[]}"#.into(),
    ] {
        let llm = after_pair([reply, roster_json(&["顾安"]), lines_json(&["顾安", "苏晴"])]);
        let (out, roster) = second_batch(&llm, EXCHANGE, 2).await;
        let reqs = llm.requests();
        assert_eq!(reqs.len(), 5);
        assert_eq!(reqs[2].schema_name, "casting_lines");
        assert_eq!(reqs[3].schema_name, "casting_roster");
        assert_eq!(reqs[4].schema_name, "casting_lines");
        assert_eq!(out.found.len(), 1);
        assert_eq!(roster.entries().len(), 3);
        assert!(roster.resolve("[新角色]").is_none());
        assert_eq!(
            out.lines[0].as_ref().unwrap().speaker.as_deref(),
            Some("顾安")
        );
        // 快速结果中原本有把握的第二句也应被正式判定替换。
        assert_eq!(
            out.lines[1].as_ref().unwrap().speaker.as_deref(),
            Some("苏晴")
        );
    }
}

#[tokio::test]
async fn known_tag_conflict_overrides_high_confidence_fast_reply() {
    let text = ["“走吗？”", "“走。”", "林舟说：", "“等一下。”", "“怎么了？”"];
    let llm = after_pair([compact("苏晴", 0.99), roster_json(&[]), lines_json(PAIR)]);
    let (out, _) = second_batch(&llm, &text, 2).await;
    let reqs = llm.requests();
    assert_eq!(reqs.len(), 5);
    assert!(reqs[2].user.contains("规则线索：林舟"));
    assert_eq!(reqs[3].schema_name, "casting_roster");
    assert_eq!(
        out.lines[0].as_ref().unwrap().speaker.as_deref(),
        Some("林舟")
    );
}

#[tokio::test]
async fn untrusted_previous_turn_does_not_enable_fast_path() {
    let mut first: Value = serde_json::from_str(&lines_json(PAIR)).unwrap();
    first["lines"][1]["confidence"] = json!(0.79);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(PAIR)),
        Ok(first.to_string()),
        Ok(roster_json(&[])),
        Ok(lines_json(PAIR)),
    ]);
    second_batch(&llm, EXCHANGE, 2).await;
    let reqs = llm.requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(reqs[2].schema_name, "casting_roster");
    assert!(!reqs[2].user.contains("前批推测 苏晴"));
}

#[tokio::test]
async fn new_tag_or_arrival_starts_with_discovery_in_same_scene() {
    for text in [
        ["“走吗？”", "“走。”", "顾安说：", "“别走。”", "“怎么了？”"],
        [
            "“走吗？”",
            "“走。”",
            "“等一下。”",
            "一个陌生人推门进来。",
            "“别走。”",
        ],
    ] {
        let llm = after_pair([roster_json(&["顾安"]), lines_json(&["顾安", "苏晴"])]);
        let (_, roster) = second_batch(&llm, &text, 2).await;
        assert!(roster.resolve("顾安").is_some());
        assert_eq!(llm.requests()[2].schema_name, "casting_roster");
    }
}

#[tokio::test]
async fn arrival_just_before_batch_boundary_keeps_evidence_for_discovery() {
    // 台词数用完后的旁白在上一批尾部。验证下一批仍能看到入场信息并发现新人。
    let text = [
        "“走吗？”",
        "“走。”",
        "一个陌生人推门进来。",
        "“留步！”",
        "“你是谁？”",
    ];
    let llm = after_pair([]).with_fallback(Box::new(|req| {
        if req.schema_name == "casting_roster" {
            Ok(roster_json(&["顾安"]))
        } else if req.schema_json.contains("[新角色]") {
            Ok(compact("[新角色]", 0.99))
        } else {
            Ok(lines_json(&["顾安", "林舟"]))
        }
    }));
    let (out, _) = second_batch(&llm, &text, 2).await;
    let reqs = llm.requests();
    let discovery = reqs[2..]
        .iter()
        .find(|r| r.schema_name == "casting_roster")
        .unwrap();
    assert!(discovery.user.contains("陌生人推门进来"));
    assert_eq!(
        out.lines
            .iter()
            .flatten()
            .next()
            .unwrap()
            .speaker
            .as_deref(),
        Some("顾安")
    );
    assert_eq!(
        reqs[2].schema_name, "casting_roster",
        "入场提示紧邻下一批首句，应直接发现新人"
    );
}

#[tokio::test]
async fn scene_break_resets_context_but_keeps_known_names() {
    for divider in ["* * *", "次日，天亮了。", "Meanwhile, at the harbor."] {
        let text = ["“旧码头。”", "“走。”", divider, "“开门。”", "“请进。”"];
        // 台词数远低于上限，只有场景切换会分批。
        let llm = after_pair([roster_json(&[]), lines_json(PAIR)]);
        second_batch(&llm, &text, 40).await;
        let reqs = llm.requests();
        assert_eq!(reqs.len(), 4);
        assert_eq!(reqs[2].schema_name, "casting_roster");
        assert!(reqs[2].user.contains("林舟"));
        assert!(reqs[2].user.contains(divider));
        assert!(!reqs[2].user.contains("旧码头"));
        assert!(!reqs[2].user.contains("前批推测"));
    }
}

#[test]
fn long_chinese_narration_keeps_both_ends_without_cutting_dialogue() {
    let background = format!("苏晴离开。{}林舟问：", "雪".repeat(3000));
    let long_turn = format!("“{}”", "慢".repeat(8100));
    let lines = rebuild_lines(&[&background, &long_turn, "“好。”"]);
    let batches = make_batches(1, &lines, 40, 10);
    assert_eq!(batches.len(), 2);
    assert_eq!(
        batches[0].start, 0,
        "首个台词单元超出软上限也应保留开场旁白"
    );
    let excerpt = &batches[0].lines[0].text;
    assert!(excerpt.starts_with("苏晴离开。") && excerpt.ends_with("林舟问："));
    assert!(excerpt.chars().count() < background.chars().count());
    assert_eq!(lines[0].text, background);
    assert_eq!(batches[0].lines[1].text, long_turn);
    assert_eq!(batches[1].lines[0].text, "“好。”");
    assert!(batches[1].context.is_empty());
}

#[tokio::test]
async fn explicit_late_speaker_outside_first_eighty_is_offered_in_both_steps() {
    let names: Vec<_> = (0..90).map(|i| format!("配角{i:03}")).collect();
    let mut entries = parse_roster(&roster_json(
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
    ))
    .unwrap();
    let mut late = parse_roster(&roster_json(&["陆遥"])).unwrap().remove(0);
    late.aliases.push("阿遥".into());
    entries.push(late);
    let mut roster = Roster::new(entries);
    let lines = rebuild_lines(&["阿遥说：", "“我在这里。”"]);
    let batch = make_batches(1, &lines, 40, 10).remove(0);
    let hints = rule_hints(&lines, Lang::Zh);
    // 本批不给出任何新名字，必须从全书角色表经别名选出第 91 人。
    let llm = FakeLlm::scripted(vec![Ok(roster_json(&[])), Ok(lines_json(&["陆遥"]))]);
    let out = cast_batch(&llm, Lang::Zh, &batch, &hints, &mut roster)
        .await
        .unwrap();
    assert_eq!(
        out.lines[1].as_ref().unwrap().speaker.as_deref(),
        Some("陆遥")
    );
    let reqs = llm.requests();
    assert!(reqs[0].user.contains("陆遥"));
    assert!(!reqs[0].user.contains("配角089"));
    let schema: Value = serde_json::from_str(&reqs[1].schema_json).unwrap();
    let speakers = schema
        .pointer("/properties/lines/items/properties/speaker/enum")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(speakers[0], "陆遥");
    assert!(speakers.len() <= 17, "普通场景最多 16 位候选加未知");
}

#[test]
fn shared_titles_do_not_link_people_across_batches() {
    for title in ["老板", "師父", "夫人", "sister", "the man"] {
        let mut roster = Roster::default();
        // 两个人分批登场，单批去重无法发现称谓歧义。
        for name in PAIR {
            let mut entries = parse_roster(&roster_json(&[name])).unwrap();
            entries[0].aliases.push(title.into());
            roster.merge_step1(entries);
            assert!(roster.resolve(title).is_none(), "{title}");
        }
        // 第三人直接以称谓登记，不能自动归到前两人中的任何一个。
        roster.merge_step1(parse_roster(&roster_json(&[title])).unwrap());
        assert_eq!(roster.entries().len(), 3);
        assert_eq!(roster.resolve(title).unwrap().name, title);
        assert!(roster.mutual().is_empty());
    }
}

#[test]
fn ambiguous_alias_stays_separate_pending_review() {
    let mut roster = Roster::new(parse_roster(&roster_json(PAIR)).unwrap());
    let mut found = parse_roster(&roster_json(&["掌柜"])).unwrap();
    found[0].aliases = PAIR.iter().map(|&s| s.into()).collect();
    roster.merge_step1(found);
    assert_eq!(roster.entries().len(), 3);
    assert_eq!(roster.resolve("掌柜").unwrap().name, "掌柜");
    assert_eq!(roster.mutual().len(), 2);
    for &name in PAIR {
        assert_eq!(roster.resolve(name).unwrap().name, name);
        assert!(roster.mutual().contains(&("掌柜".into(), name.into())));
    }
}

fn run_locked(text: &str, locked: &[bool], llm: Arc<FakeLlm>) {
    let dir = tempfile::tempdir().unwrap();
    let path = book_from_text(dir.path(), text);
    let project = Project::open(&path).unwrap();
    let chapter = project.chapters().unwrap()[0].id;
    let narrator = project.characters().unwrap()[0].id;
    let dialogue: Vec<_> = project
        .segments(chapter, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    assert_eq!(dialogue.len(), locked.len());
    for (&id, &lock) in dialogue.iter().zip(locked) {
        if lock {
            project.set_segment_speaker(id, narrator).unwrap();
        }
    }
    drop(project);
    let (listener, rx) = events();
    let runner = CastingRunner::start(
        &path,
        CastingScope::Book,
        llm,
        "fake",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    let events = wait_terminal(&rx);
    assert!(
        matches!(events.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{events:?}"
    );
    drop(runner);
    let p = Project::open(&path).unwrap();
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), locked.iter().filter(|&&v| !v).count());
    if text.contains("等一下。我来了") {
        let issues = aw_casting::review_risks(&p).unwrap();
        assert_eq!(issues.len(), 1);
        assert!(issues[0].reason.contains("已锁定"));
        assert_eq!(issues[0].segment_ids, vec![dialogue[1]]);
    }
    for (&id, &lock) in dialogue.iter().zip(locked) {
        let segment = p.segment(id).unwrap();
        assert_eq!(segment.speaker_locked, lock);
        if lock {
            assert_eq!(segment.character_id, Some(narrator));
        }
        assert_eq!(drafts.iter().any(|d| d.segment_id == id), !lock);
    }
}

#[test]
fn all_locked_skips_engine_and_drafts() {
    let llm = Arc::new(FakeLlm::scripted(vec![]));
    run_locked(
        "林舟说：“走吧。”\n\n苏晴说：“等一下。”",
        &[true, true],
        llm.clone(),
    );
    assert!(llm.requests().is_empty());
}

#[test]
fn locked_line_is_context_only_and_partial_quote_writes_just_unlocked_segments() {
    for text in [
        "林舟说：“等一下。”\n\n苏晴说：“我来了。”",
        "林舟说：“等一下。我来了。”",
    ] {
        let llm = Arc::new(FakeLlm::scripted(vec![
            Ok(roster_json(&["林舟"])),
            Ok(lines_json(&["林舟"])),
        ]));
        run_locked(text, &[true, false], llm.clone());
        let reqs = llm.requests();
        assert_eq!(reqs.len(), 2);
        for req in &reqs {
            assert!(req.user.contains("人工确认"));
            assert!(req.user.contains("等一下"));
            assert!(req.user.contains("D1:"));
            assert!(!req.user.contains("D2:"));
        }
        let schema: Value = serde_json::from_str(&reqs[1].schema_json).unwrap();
        assert_eq!(schema["properties"]["lines"]["maxItems"], 1);
    }
}

#[test]
fn long_narrative_gap_preserves_both_speech_tags_and_offsets() {
    let scenery = "风".repeat(1100);
    let mut input = vec!["“你好。”", "林舟说。"];
    input.extend(std::iter::repeat_n(scenery.as_str(), 22));
    input.extend(["苏晴问：", "“等谁呢？”"]);
    let lines = rebuild_lines(&input);
    let batches = make_batches(1, &lines, 40, 10);
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].lines[1].text, "林舟说。");
    let end = &batches[1];
    assert_eq!(end.lines[end.lines.len() - 2].text, "苏晴问：");
    for batch in batches {
        assert_eq!(batch.dialogue_count(), 1);
        assert_eq!(
            batch.lines,
            lines[batch.start..batch.start + batch.lines.len()]
        );
        assert!(
            batch
                .lines
                .iter()
                .map(|l| l.text.chars().count())
                .sum::<usize>()
                <= 8000
        );
    }
}

#[test]
fn malformed_or_unbounded_role_metadata_is_rejected() {
    for aliases in [
        json!(["昵称", 42]),
        json!(vec!["别名"; 25]),
        json!(["指令\n分隔"]),
    ] {
        let bad = json!({"characters":[{"name":"林舟","aliases":aliases,
            "gender":"male","age":"adult","description":""}]});
        assert!(parse_roster(&bad.to_string()).is_err());
    }
}
