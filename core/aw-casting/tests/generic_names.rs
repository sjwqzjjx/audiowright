// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! “少年”“男人”这类泛称只在当场有效：不当全书别名，也不把不同的人自动并成一个。

mod common;

use std::sync::Arc;

use aw_casting::{
    AssignContext, CastingConfig, CastingRunner, CastingScope, Line, LineKind, ReviewDecision,
    Roster, RosterEntry, apply_review, builtin_voices, display_name, make_batches,
};
use aw_cloud::LlmJsonRequest;
use aw_project::{AgeGroup, Gender, Project};
use aw_text::Lang;
use common::{FakeLlm, Responder, book_from_text, events, lines_json, roster_json, wait_terminal};

fn entry(name: &str, aliases: &[&str]) -> RosterEntry {
    RosterEntry {
        person_id: None,
        name: name.into(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        existing_id: None,
        first_seen_segment: None,
    }
}

const GENERIC: &[&str] = &[
    "少年",
    "男人",
    "女人",
    "老者",
    "年轻人",
    "中年男人",
    "黑衣人",
    "士兵",
    "少年甲",
    "士兵1",
    "士兵A",
    "the boy",
    "old man",
    "The Woman",
];

#[test]
fn a_generic_alias_never_absorbs_a_later_stranger() {
    for generic in GENERIC {
        let mut r = Roster::default();
        r.merge_step1(vec![entry("陈伶", &["阿伶", generic])]);
        assert_eq!(r.entries()[0].aliases, ["阿伶"], "{generic}");
        r.merge_step1(vec![entry(generic, &[])]);
        assert_eq!(r.entries().len(), 2, "{generic} 被并进了陈伶");
        assert_eq!(r.resolve("阿伶").unwrap().name, "陈伶");
    }
}

#[test]
fn a_generic_entry_with_a_real_alias_only_suggests_a_merge() {
    let mut r = Roster::default();
    r.merge_step1(vec![entry("陈伶", &[])]);
    r.merge_step1(vec![entry("少年", &["陈伶"])]);
    assert_eq!(r.entries().len(), 2);
    assert_eq!(r.merge_suggestions(), [("少年".into(), "陈伶".into())]);
}

#[test]
fn proper_names_and_specific_titles_stay_global() {
    for name in [
        "韩蒙",
        "白银之王",
        "左公公",
        "老李",
        "Theodore",
        "Mr. Oldman",
    ] {
        let mut r = Roster::default();
        r.merge_step1(vec![entry("某甲", &[name])]);
        r.merge_step1(vec![entry(name, &[])]);
        assert_eq!(r.entries().len(), 1, "{name} 应仍可作为别名认人");
        assert_eq!(display_name(name), name);
    }
}

/// 第 1 步回 `names`；第 2 步像真实模型那样，从名单里原样选第一个以 `names[0]` 开头的。
fn responder(names: &'static [&'static str]) -> Responder {
    Box::new(move |req: &LlmJsonRequest| {
        if req.schema_name == "casting_roster" {
            return Ok(roster_json(names));
        }
        let schema: serde_json::Value = serde_json::from_str(&req.schema_json).unwrap();
        let lines = &schema["properties"]["lines"];
        let speaker = lines["items"]["properties"]["speaker"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| s.starts_with(names[0]))
            .unwrap();
        let n = lines["minItems"].as_u64().unwrap() as usize;
        Ok(lines_json(&vec![speaker; n]))
    })
}

fn cast(path: &std::path::Path, names: &'static [&'static str]) {
    cast_in(path, names, 40);
}

fn cast_in(path: &std::path::Path, names: &'static [&'static str], batch_dialogue: usize) {
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(responder(names)));
    let (listener, rx) = events();
    let config = CastingConfig {
        batch_dialogue,
        context_lines: 0,
    };
    let _r = CastingRunner::start(path, CastingScope::Book, llm, "fake", listener, config).unwrap();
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

/// 接受“少年 → 陈伶”只说明这一处是他，不能把“少年”记成他的永久别名。
#[test]
fn accepting_a_local_merge_does_not_store_the_generic_alias() {
    let dir = tempfile::tempdir().unwrap();
    let path = book_from_text(dir.path(), "少年说：“走吧。”\n\n陈伶说：“好。”");
    cast(&path, &["少年", "陈伶"]);
    let p = Project::open(&path).unwrap();
    let review = aw_casting::review(&p).unwrap();
    let local = review
        .characters
        .iter()
        .find(|c| c.display_name == "少年")
        .unwrap_or_else(|| panic!("{review:?}"));
    assert!(local.name.starts_with("少年〔"));
    let decision = ReviewDecision {
        accepted_merges: vec![(local.name.clone(), "陈伶".into())],
        ..Default::default()
    };
    apply_review(&p, &decision, &ctx()).unwrap();
    let people: Vec<_> = p
        .characters()
        .unwrap()
        .into_iter()
        .filter(|c| !c.is_narrator)
        .collect();
    assert_eq!(people.len(), 1, "{people:?}");
    assert_eq!(people[0].name, "陈伶");
    assert!(people[0].aliases.is_empty(), "{people:?}");
}

/// 工程里已有同名角色（可能是用户有意建的）：仍可选，新的同名称谓只给合并建议。
#[test]
fn an_existing_character_named_generically_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = book_from_text(dir.path(), "少年说：“走吧。”");
    let p = Project::open(&path).unwrap();
    let id = p
        .add_character("少年", Gender::Male, AgeGroup::Young)
        .unwrap();
    drop(p);
    cast(&path, &["少年"]);
    let p = Project::open(&path).unwrap();
    let review = aw_casting::review(&p).unwrap();
    // 新出现的“少年”未必是他：分开列，建议并进已有角色，由用户确认
    assert_eq!(
        review.merge_suggestions,
        [("少年〔1-0〕".into(), "少年".into())],
        "{review:?}"
    );
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    let people = p.characters().unwrap();
    assert!(
        people.iter().any(|c| c.id == id && c.name == "少年"),
        "{people:?}"
    );
}

/// 工程里已有两个同名“少年”时，按名字分不清是哪一个：不拿它们当候选，也不建议并进去。
#[test]
fn duplicate_generic_characters_never_break_review_or_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = book_from_text(dir.path(), "少年说：“走吧。”\n\n少年说：“回来。”");
    cast_in(&path, &["少年"], 1);
    let p = Project::open(&path).unwrap();
    apply_review(&p, &ReviewDecision::default(), &ctx()).unwrap();
    let same = p.characters().unwrap();
    assert_eq!(same.iter().filter(|c| c.name == "少年").count(), 2);
    drop(p);
    cast(&path, &["少年"]);
    let p = Project::open(&path).unwrap();
    let review = aw_casting::review(&p).unwrap();
    assert_eq!(review.unknown_lines, 0, "{review:?}");
    let decision = ReviewDecision {
        accepted_merges: review.merge_suggestions.clone(),
        ..Default::default()
    };
    apply_review(&p, &decision, &ctx()).unwrap();
}

/// 模型说“少年又叫陈伶”而陈伶还没出现过：用真名，不能把真名丢掉。
#[test]
fn a_real_alias_of_a_generic_entry_becomes_the_name() {
    let line = |i: i64, kind, text: &str| Line {
        kind,
        para: 1,
        text: text.into(),
        segment_ids: vec![i],
        note: None,
    };
    let lines = [
        line(1, LineKind::Narration, "少年名叫陈伶，人称阿伶。他说："),
        line(2, LineKind::Dialogue, "“走吧。”"),
    ];
    let batch = make_batches(1, &lines, 4, 0).remove(0);
    let mut r = Roster::default();
    let mut found = vec![entry("少年", &["陈伶", "阿伶", "书外名"])];
    r.merge_in_batch(&batch, &mut found, Lang::Zh);
    assert_eq!(found[0].name, "陈伶");
    assert_eq!(r.entries().len(), 1);
    assert_eq!(r.entries()[0].aliases, ["阿伶"]);
}
