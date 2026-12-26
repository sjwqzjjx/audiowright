// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! m-8：复核的临时故障（超时、限流、断线、服务不可用、请求取消）下次重跑本批仍可自动复核；
//! 确定性失败（输出不合格、调用次数用完、鉴权失败、服务明确报错）不再自动重试，只转人工。

use std::cell::Cell;

use aw_casting::{
    Batch, Line, LineCast, LineKind, Roster, RosterEntry, StepError, make_batches, rule_hints,
};
use aw_cloud::{LlmError, LlmJsonRequest};
use aw_project::{AgeGroup, Emotion, Gender};
use aw_text::Lang;
use serde_json::json;

fn entry(name: &str) -> RosterEntry {
    RosterEntry {
        person_id: None,
        name: name.into(),
        aliases: vec![],
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        existing_id: None,
        first_seen_segment: None,
    }
}

fn line(i: usize, text: &str) -> Line {
    Line {
        kind: if text.starts_with('“') {
            LineKind::Dialogue
        } else {
            LineKind::Narration
        },
        para: i as u32,
        text: text.into(),
        segment_ids: vec![i as i64 + 100],
        note: None,
    }
}

fn cast(name: &str) -> Option<LineCast> {
    Some(LineCast {
        speaker: Some(name.into()),
        emotion: Emotion::Angry,
        intensity: 0.6,
        confidence: 0.95,
    })
}

/// 标签写着林舟、模型却判给苏晴：一定会产生一个疑点。
fn suspicious() -> (Batch, Roster, Vec<Option<LineCast>>) {
    let texts = ["林舟说：", "“去吧。”", "“好。”"];
    let lines: Vec<_> = texts.iter().enumerate().map(|(i, t)| line(i, t)).collect();
    let mut b = make_batches(3, &lines, 40, 10).remove(0);
    b.lines[1].para = 0;
    let before = Roster::new(vec![entry("林舟"), entry("苏晴")]);
    (b, before, vec![None, cast("苏晴"), cast("林舟")])
}

/// 先用给定错误让复核失败一次，再在同一份角色表上重跑本批，返回第二次是否发起了复核。
async fn retried_after(error: fn() -> StepError) -> bool {
    let (b, before, casts) = suspicious();
    let hints = rule_hints(&b.lines, Lang::Zh);
    let mut work = before.clone();
    let mut first = casts.clone();
    let failing = async |_req: LlmJsonRequest| Err(error());
    let report = b
        .review_local(&failing, Lang::Zh, &hints, &before, &mut work, &mut first)
        .await
        .unwrap();
    assert!(!report.is_empty(), "应有疑点");
    assert!(report.iter().all(|r| r.failed.is_some()), "{report:?}");
    let again = Cell::new(0);
    let ok = async |_req: LlmJsonRequest| {
        again.set(again.get() + 1);
        Ok(json!({"changes":[]}).to_string())
    };
    let before = work.clone();
    let mut second = casts.clone();
    b.review_local(&ok, Lang::Zh, &hints, &before, &mut work, &mut second)
        .await
        .unwrap();
    again.get() == 1
}

#[tokio::test]
async fn transient_review_failures_can_be_reviewed_again() {
    let transient: [fn() -> StepError; 5] = [
        || StepError::Timeout,
        || StepError::Llm(LlmError::Network("断线".into())),
        || StepError::Llm(LlmError::RateLimited { retry_after_ms: 0 }),
        || StepError::Llm(LlmError::Unavailable("HTTP 503".into())),
        || StepError::Llm(LlmError::Cancelled),
    ];
    for (i, e) in transient.into_iter().enumerate() {
        assert!(
            retried_after(e).await,
            "第 {i} 种临时故障后应能再次自动复核"
        );
    }
}

#[tokio::test]
async fn definite_review_failures_are_not_retried_automatically() {
    let definite: [fn() -> StepError; 5] = [
        || StepError::Budget,
        || StepError::Invalid("不合格".into()),
        || StepError::Llm(LlmError::InvalidOutput("坏".into())),
        || StepError::Llm(LlmError::Auth("401".into())),
        || StepError::Llm(LlmError::Other("HTTP 400".into())),
    ];
    for (i, e) in definite.into_iter().enumerate() {
        assert!(!retried_after(e).await, "第 {i} 种确定失败不应再次自动复核");
    }
}

/// 复核成功后同一批不再重复复核（保持原有的“每批一次”）。
#[tokio::test]
async fn successful_review_is_not_repeated() {
    let (b, before, casts) = suspicious();
    let hints = rule_hints(&b.lines, Lang::Zh);
    let mut work = before.clone();
    let calls = Cell::new(0);
    let ok = async |_req: LlmJsonRequest| {
        calls.set(calls.get() + 1);
        Ok(json!({"changes":[]}).to_string())
    };
    for _ in 0..2 {
        let mut c = casts.clone();
        b.review_local(&ok, Lang::Zh, &hints, &before, &mut work, &mut c)
            .await
            .unwrap();
    }
    assert_eq!(calls.get(), 1);
}
