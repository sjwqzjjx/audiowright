// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 单批两步调用：校验、重试 1 次、enum 含已知角色、没有台词不调用。

mod common;

use aw_casting::{
    Batch, Line, LineKind, Roster, RosterEntry, StepError, cast_batch, make_batches, rule_hints,
};
use aw_cloud::LlmError;
use aw_project::{AgeGroup, Gender};
use aw_text::Lang;
use common::{FakeLlm, lines_json, roster_json};

fn l(kind: char, para: u32, text: &str, id: i64) -> Line {
    Line {
        kind: if kind == 'D' {
            LineKind::Dialogue
        } else {
            LineKind::Narration
        },
        para,
        text: text.into(),
        segment_ids: vec![id],
        note: None,
    }
}

fn sample() -> (Batch, Vec<Line>) {
    let lines = vec![
        l('N', 1, "雨夜，客栈。", 1),
        l('D', 2, "“客官，打尖还是住店？”", 2),
        l('D', 3, "“一壶酒。”", 3),
        l('N', 3, "萧寒说。", 4),
    ];
    let b = make_batches(1, &lines, 40, 10).remove(0);
    (b, lines)
}

fn known(name: &str) -> RosterEntry {
    RosterEntry {
        person_id: None,
        name: name.into(),
        aliases: vec![],
        gender: Gender::Female,
        age: AgeGroup::Adult,
        description: "老板娘".into(),
        existing_id: Some(7),
        first_seen_segment: None,
    }
}

#[tokio::test]
async fn two_steps_happy_path() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒", "柳三娘"])),
        Ok(lines_json(&["柳三娘", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    let out = cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    assert_eq!(out.lines.len(), 4);
    assert!(out.lines[0].is_none());
    assert_eq!(
        out.lines[1].as_ref().unwrap().speaker.as_deref(),
        Some("柳三娘")
    );
    assert_eq!(
        out.lines[2].as_ref().unwrap().speaker.as_deref(),
        Some("萧寒")
    );
    assert_eq!(roster.entries().len(), 2);
    let reqs = llm.requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].schema_json.contains("\"characters\""));
    assert!(
        reqs[1].user.contains("D2: “一壶酒。”（规则线索：萧寒）"),
        "{}",
        reqs[1].user
    );
    assert!(reqs[1].schema_json.contains("\"minItems\":2"));
    // 新角色记下首次出现的句子
    assert_eq!(roster.resolve("萧寒").unwrap().first_seen_segment, Some(2));
}

#[tokio::test]
async fn unknown_maps_to_none() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒"])),
        Ok(lines_json(&["未知", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    let out = cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    assert_eq!(out.lines[1].as_ref().unwrap().speaker, None);
}

#[tokio::test]
async fn retry_once_on_invalid() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒"])),
        Ok(lines_json(&["他", "萧寒"])),
        Ok(lines_json(&["萧寒", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    let reqs = llm.requests();
    assert_eq!(reqs.len(), 3);
    assert!(
        reqs[2].user.contains("不在说话人列表里"),
        "重试时附上错误：{}",
        reqs[2].user
    );
}

#[tokio::test]
async fn invalid_three_times_fails_batch() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒"])),
        Ok(lines_json(&["萧寒"])),
        Err(LlmError::InvalidOutput("JSON 无法解析".into())),
        Ok(lines_json(&["萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    let err = cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap_err();
    assert!(matches!(err, StepError::Invalid(_)), "{err:?}");
}

#[tokio::test]
async fn network_error_is_not_retried() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![Err(LlmError::Network("断了".into()))]);
    let mut roster = Roster::new(vec![]);
    let err = cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap_err();
    assert_eq!(err, StepError::Llm(LlmError::Network("断了".into())));
    assert_eq!(llm.requests().len(), 1);
}

#[tokio::test]
async fn speaker_enum_includes_known() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒"])),
        Ok(lines_json(&["柳三娘", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![known("柳三娘")]);
    let out = cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    let reqs = llm.requests();
    assert!(reqs[0].user.contains("柳三娘"), "已知角色表进第 1 步提示词");
    assert!(
        reqs[1]
            .schema_json
            .contains("[\"萧寒\",\"柳三娘\",\"未知\"]"),
        "{}",
        reqs[1].schema_json
    );
    assert_eq!(
        out.lines[1].as_ref().unwrap().speaker.as_deref(),
        Some("柳三娘")
    );
}

#[tokio::test]
async fn no_dialogue_skips_llm() {
    let lines = vec![l('N', 1, "只有旁白。", 1)];
    let b = Batch {
        chapter_id: 1,
        no: 0,
        start: 0,
        context: vec![],
        lines: lines.clone(),
    };
    let llm = FakeLlm::scripted(vec![]);
    let mut roster = Roster::new(vec![]);
    let out = cast_batch(&llm, Lang::Zh, &b, &[None], &mut roster)
        .await
        .unwrap();
    assert_eq!(out.lines, vec![None]);
    assert!(llm.requests().is_empty());
}

#[tokio::test]
async fn retelling_inherits_outer_speaker() {
    let lines = vec![
        l(
            'D',
            1,
            "“The first thing that put us out was that advertisement.",
            1,
        ),
        l(
            'D',
            2,
            "“‘I wish to the Lord, Mr. Wilson,’ says he, ‘that I was a red-headed man.’",
            2,
        ),
        l('D', 3, "“‘Why that?’ I asks.", 3),
    ];
    let b = make_batches(1, &lines, 40, 10).remove(0);
    let hints = rule_hints(&lines, Lang::En);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["Wilson", "Spaulding"])),
        Ok(lines_json(&["Wilson", "Spaulding", "Wilson"])),
    ]);
    let mut roster = Roster::new(vec![]);
    let out = cast_batch(&llm, Lang::En, &b, &hints, &mut roster)
        .await
        .unwrap();
    let speakers: Vec<_> = out
        .lines
        .iter()
        .map(|c| c.as_ref().unwrap().speaker.clone())
        .collect();
    assert_eq!(speakers, vec![Some("Wilson".into()); 3]);
    let conf: Vec<f32> = out
        .lines
        .iter()
        .map(|c| c.as_ref().unwrap().confidence)
        .collect();
    assert!(conf[1] < 0.8, "后处理改判的句子降置信度：{conf:?}");
    assert!(conf[2] >= 0.8, "没改判的不降：{conf:?}");
}

async fn speakers_of(lines: &[Line], names: &[&str], said: &[&str]) -> Vec<Option<String>> {
    let b = make_batches(1, lines, 40, 10).remove(0);
    let hints = rule_hints(lines, Lang::En);
    let llm = FakeLlm::scripted(vec![Ok(roster_json(names)), Ok(lines_json(said))]);
    let mut roster = Roster::new(vec![]);
    cast_batch(&llm, Lang::En, &b, &hints, &mut roster)
        .await
        .unwrap()
        .lines
        .into_iter()
        .flatten()
        .map(|c| c.speaker)
        .collect()
}

#[tokio::test]
async fn apostrophe_contraction_is_not_retelling() {
    let lines = vec![
        l('D', 1, "\"Where are you going?\"", 1),
        l('D', 2, "\"'Tis none of your business,\"", 2),
        l('D', 3, "\"'Ere, you! Come back!\"", 3),
    ];
    let got = speakers_of(&lines, &["Pip", "Joe"], &["Pip", "Joe", "Pip"]).await;
    assert_eq!(
        got,
        vec![Some("Pip".into()), Some("Joe".into()), Some("Pip".into())]
    );
}

#[tokio::test]
async fn retelling_does_not_override_explicit_tag() {
    let lines = vec![
        l('D', 1, "“Listen to me.”", 1),
        l('D', 2, "“‘Run!’ they told me,”", 2),
        l('N', 2, "said Joe.", 3),
    ];
    let hints = rule_hints(&lines, Lang::En);
    assert!(
        hints[1].as_ref().and_then(|h| h.candidate.as_deref()) == Some("Joe"),
        "前提：规则从标签认出 Joe：{hints:?}"
    );
    let got = speakers_of(&lines, &["Pip", "Joe"], &["Pip", "Joe"]).await;
    assert_eq!(got, vec![Some("Pip".into()), Some("Joe".into())]);
}

#[tokio::test]
async fn truncated_output_retries_with_more_tokens() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒"])),
        Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into())),
        Ok(lines_json(&["萧寒", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    let reqs = llm.requests();
    assert_eq!(
        reqs[2].max_tokens,
        reqs[1].max_tokens * 2,
        "截断后加大上限重试"
    );
}

/// 思考型接口偶尔会想个没完：连续两次截断后还要再试一次（共 3 次），上限继续加倍。
#[tokio::test]
async fn truncated_twice_still_gets_a_third_try() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    let truncated = || Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into()));
    let llm = FakeLlm::scripted(vec![
        truncated(),
        truncated(),
        Ok(roster_json(&["萧寒"])),
        Ok(lines_json(&["萧寒", "萧寒"])),
    ]);
    let mut roster = Roster::new(vec![]);
    cast_batch(&llm, Lang::Zh, &b, &hints, &mut roster)
        .await
        .unwrap();
    let reqs = llm.requests();
    assert_eq!(reqs[2].max_tokens, reqs[0].max_tokens * 4);
}

/// 第一人称叙述者是一个角色（台词归到同一人，不是“未知”），但仍不凭原著记忆补名。
#[test]
fn prompts_treat_first_person_narrator_as_a_character() {
    let (b, lines) = sample();
    let hints = rule_hints(&lines, Lang::Zh);
    for (lang, label, memory, tag) in [
        (
            Lang::En,
            "I (narrator)",
            "Do not guess names from memory",
            "I said",
        ),
        (Lang::Zh, "我（叙述者）", "不得根据原著记忆补名", "我说"),
    ] {
        let (roster_system, _) = aw_casting::roster_prompt(lang, &b, &hints, &[]);
        assert!(roster_system.contains(label), "{roster_system}");
        assert!(roster_system.contains(memory), "{roster_system}");
        let (lines_system, _) = aw_casting::lines_prompt(lang, &b, &hints, &[]);
        assert!(lines_system.contains(tag), "{lines_system}");
    }
}

#[tokio::test]
async fn truncated_attribution_splits_dialogue_and_reuses_roster() {
    let (b, lines) = sample();
    let truncated = || Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into()));
    let llm = FakeLlm::scripted(vec![
        Ok(roster_json(&["萧寒", "柳三娘"])),
        truncated(),
        truncated(),
        truncated(),
        Ok(lines_json(&["柳三娘"])),
        Ok(lines_json(&["萧寒"])),
    ]);
    let out = cast_batch(
        &llm,
        Lang::Zh,
        &b,
        &rule_hints(&lines, Lang::Zh),
        &mut Roster::default(),
    )
    .await
    .unwrap();
    let requests = llm.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.schema_name == "casting_roster")
            .count(),
        1
    );
    assert!(
        requests[4..]
            .iter()
            .all(|r| r.schema_json.contains("\"minItems\":1"))
    );
    assert_eq!(out.lines.len(), 4);
    assert_eq!(
        out.lines[1].as_ref().unwrap().speaker.as_deref(),
        Some("柳三娘")
    );
    assert_eq!(
        out.lines[2].as_ref().unwrap().speaker.as_deref(),
        Some("萧寒")
    );
    assert!(out.lines[0].is_none() && out.lines[3].is_none());
}

#[tokio::test]
async fn split_shares_attempt_budget_and_rolls_back_partial_roster() {
    let (b, lines) = sample();
    let truncated = || Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into()));
    let llm = FakeLlm::scripted(vec![
        truncated(),
        truncated(),
        truncated(),
        Ok(roster_json(&["柳三娘"])),
        Ok(roster_json(&["萧寒"])),
        truncated(),
        truncated(),
        Ok(lines_json(&["柳三娘", "萧寒"])),
    ]);
    let mut roster = Roster::default();
    let result = cast_batch(
        &llm,
        Lang::Zh,
        &b,
        &rule_hints(&lines, Lang::Zh),
        &mut roster,
    )
    .await;
    assert!(matches!(result, Err(StepError::Budget)), "{result:?}");
    assert!(roster.entries().is_empty());
    assert_eq!(llm.requests().len(), 7);
    assert!(llm.requests().iter().all(|r| r.max_tokens <= 8192));
}

#[tokio::test]
async fn rate_limit_exhausted_by_adapter_does_not_retry() {
    let (b, lines) = sample();
    let err = LlmError::RateLimited {
        retry_after_ms: 5000,
    };
    let llm = FakeLlm::scripted(vec![Err(err.clone())]);
    let result = cast_batch(
        &llm,
        Lang::Zh,
        &b,
        &rule_hints(&lines, Lang::Zh),
        &mut Roster::default(),
    )
    .await;
    assert_eq!(result, Err(StepError::Llm(err)));
    assert_eq!(llm.requests().len(), 1);
}
