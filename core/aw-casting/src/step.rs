// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 单批的两步调用（设计 §3.2）：第 1 步角色表 → 并进角色表 → 第 2 步逐句判定（speaker 限定为
//! 本批角色 + 已知角色 + 未知）。每步本地校验，不合格把错误附上重试 1 次，仍不合格本批失败。

use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};
use aw_project::Emotion;
use aw_text::Lang;

use crate::{
    Batch, LineKind, Roster, RosterEntry, RuleHint, lines_prompt, lines_schema, parse_lines,
    parse_roster, roster_prompt, roster_schema, unknown_speaker,
};

/// 每批给 LLM 看的已知角色上限。
pub const MAX_KNOWN_CHARACTERS: usize = 80;
/// 每步最多调用次数（首次 + 重试 1 次）。
const MAX_ATTEMPTS: usize = 2;
const TEMPERATURE: f32 = 0.3;
const ROSTER_MAX_TOKENS: u32 = 2048;

/// 一句台词的判定。`speaker` 为空表示“未知”。
#[derive(Debug, Clone, PartialEq)]
pub struct LineCast {
    pub speaker: Option<String>,
    pub emotion: Emotion,
    pub intensity: f32,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchOutcome {
    /// 与 `batch.lines` 等长，旁白为 None。
    pub lines: Vec<Option<LineCast>>,
    /// 第 1 步给出的角色（已并进角色表）。
    pub found: Vec<RosterEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StepError {
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error("LLM 两次输出都不合格：{0}")]
    Invalid(String),
}

/// `hints` 与 `batch.lines` 等长。
pub async fn cast_batch(
    engine: &dyn LlmEngine,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &mut Roster,
) -> Result<BatchOutcome, StepError> {
    let n = batch.dialogue_count();
    if n == 0 {
        return Ok(BatchOutcome {
            lines: vec![None; batch.lines.len()],
            found: Vec::new(),
        });
    }
    let first_dialogue = batch
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Dialogue)
        .and_then(|l| l.segment_ids.first().copied());

    let (system, user) = roster_prompt(
        lang,
        batch,
        hints,
        &roster.prompt_view(MAX_KNOWN_CHARACTERS),
    );
    let req = request(
        system,
        user,
        "casting_roster",
        roster_schema(),
        ROSTER_MAX_TOKENS,
    );
    let mut found = ask(engine, lang, req, parse_roster).await?;
    for f in &mut found {
        f.first_seen_segment = first_dialogue;
    }
    roster.merge_step1(found.clone());

    let speakers = batch_speakers(roster, &found);
    let mut enum_names: Vec<String> = speakers.iter().map(|e| e.name.clone()).collect();
    enum_names.push(unknown_speaker(lang).to_string());
    let (system, user) = lines_prompt(lang, batch, hints, &speakers);
    let max_tokens = 200 + 60 * u32::try_from(n).unwrap_or(u32::MAX / 120);
    let req = request(
        system,
        user,
        "casting_lines",
        lines_schema(n, &enum_names),
        max_tokens,
    );
    let verdicts = ask(engine, lang, req, |json| parse_lines(json, n, &enum_names)).await?;

    let unknown = unknown_speaker(lang);
    let mut it = verdicts.into_iter();
    let lines = batch
        .lines
        .iter()
        .map(|l| match l.kind {
            LineKind::Narration => None,
            LineKind::Dialogue => it.next().map(|v| LineCast {
                speaker: (v.speaker != unknown)
                    .then(|| roster.resolve(&v.speaker).map(|e| e.name.clone()))
                    .flatten(),
                emotion: v.emotion,
                intensity: v.intensity,
                confidence: v.confidence,
            }),
        })
        .collect();
    Ok(BatchOutcome {
        lines: retelling_follows_teller(batch, lines),
        found,
    })
}

/// 整句以“‘开头的是某人在复述往事（引号里套引号）：说话人沿用本批前一句非复述台词的说话人
/// （Ruling：模型常把它判给被复述的人；按标注约定应归正在讲的人）。本批开头就是复述句时不动。
fn retelling_follows_teller(
    batch: &Batch,
    mut lines: Vec<Option<LineCast>>,
) -> Vec<Option<LineCast>> {
    let mut teller: Option<Option<String>> = None;
    for (l, cast) in batch.lines.iter().zip(lines.iter_mut()) {
        let Some(cast) = cast else { continue };
        if is_retelling(&l.text) {
            if let Some(t) = &teller {
                cast.speaker = t.clone();
            }
        } else {
            teller = Some(cast.speaker.clone());
        }
    }
    lines
}

fn is_retelling(text: &str) -> bool {
    let mut it = text.trim_start().chars();
    matches!(
        (it.next(), it.next()),
        (Some('“' | '"' | '「'), Some('‘' | '\'' | '『'))
    )
}

/// 第 2 步可选的角色：本批第 1 步给出的（换成角色表里的规范名）在前，其余已知角色在后。
fn batch_speakers<'a>(roster: &'a Roster, found: &[RosterEntry]) -> Vec<&'a RosterEntry> {
    let mut out: Vec<&RosterEntry> = Vec::new();
    let candidates = found
        .iter()
        .filter_map(|f| roster.resolve(&f.name))
        .chain(roster.prompt_view(MAX_KNOWN_CHARACTERS));
    for e in candidates {
        if !out.iter().any(|x| x.name == e.name) {
            out.push(e);
        }
    }
    out
}

fn request(
    system: String,
    user: String,
    name: &str,
    schema: String,
    max_tokens: u32,
) -> LlmJsonRequest {
    LlmJsonRequest {
        system,
        user,
        schema_name: name.into(),
        schema_json: schema,
        max_tokens,
        temperature: TEMPERATURE,
        seed: None,
    }
}

/// 调用 + 校验，不合格（含引擎报 InvalidOutput）附上错误重试；其他引擎错误直接返回。
async fn ask<T>(
    engine: &dyn LlmEngine,
    lang: Lang,
    mut req: LlmJsonRequest,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, StepError> {
    let original = req.user.clone();
    let mut last = String::new();
    for _ in 0..MAX_ATTEMPTS {
        match engine.complete_json(req.clone()).await {
            Ok(raw) => match parse(&raw) {
                Ok(v) => return Ok(v),
                Err(e) => last = e,
            },
            Err(LlmError::InvalidOutput(e)) => last = e,
            Err(e) => return Err(StepError::Llm(e)),
        }
        req.user = match lang {
            Lang::En => {
                format!("{original}\n\nYour previous output was invalid: {last}\nOutput again.")
            }
            _ => format!("{original}\n\n上一次的输出不合格：{last}\n请重新输出。"),
        };
    }
    Err(StepError::Invalid(last))
}
