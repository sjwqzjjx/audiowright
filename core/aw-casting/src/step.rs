// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 同场优先复用活跃人物，其他情况使用两步调用（设计 §3.2）：第 1 步角色表 → 并进角色表 → 第 2 步逐句判定（speaker 限定为
//! 本批角色 + 已知角色 + 未知）。每步本地校验，不合格把错误附上有限次重试，仍不合格本批失败。

use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};
use aw_project::Emotion;
use aw_text::Lang;

use crate::{
    Batch, LineKind, Roster, RosterEntry, RuleHint, lines_prompt, parse_roster, roster_prompt,
    roster_schema, unknown_speaker,
};

/// 每批给 LLM 看的已知角色上限。
pub const MAX_KNOWN_CHARACTERS: usize = 80;
/// 每步最多调用次数（含首次）。
/// 思考型接口偶尔会想到上限：截断后加倍再试，最多 3 次。
const MAX_ATTEMPTS: usize = 3;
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
    #[error("LLM 多次输出都不合格：{0}")]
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

    let mut batch = batch.clone();
    let fast = crate::scene::prepare(roster, &mut batch, hints, lang);
    let mut work = roster.clone();
    let mut found = Vec::new();
    let mut result = None;
    if fast {
        // 快速判定若出现新人、未知、低把握、规则冲突或格式不兼容，整批回退到原有两步。
        match attribute(engine, lang, &batch, hints, &work, &[], true).await {
            Ok(lines)
                if lines.iter().zip(hints).all(|(v, h)| {
                    v.as_ref().is_none_or(|v| {
                        v.confidence >= 0.8
                            && v.speaker
                                .as_deref()
                                .is_some_and(|s| !crate::scene::conflict(&work, s, h))
                    })
                }) =>
            {
                result = Some(lines);
            }
            Ok(_) | Err(StepError::Invalid(_)) => {}
            Err(e) => return Err(e),
        }
    }
    let lines = if let Some(lines) = result {
        lines
    } else {
        let known = crate::scene::candidates(&work, &batch, hints);
        let (system, user) = roster_prompt(lang, &batch, hints, &known);
        let req = request(
            system,
            user,
            "casting_roster",
            roster_schema(n),
            ROSTER_MAX_TOKENS,
        );
        found = ask(engine, lang, req, MAX_ATTEMPTS, |json| {
            let items = parse_roster(json)?;
            if items.len() > n {
                return Err(format!("本批仅有 {n} 个台词单元，角色表超出上限"));
            }
            Ok(items)
        })
        .await?;
        found.retain(|f| !crate::prompt::is_reserved_name(&f.name));
        for f in &mut found {
            f.aliases.retain(|a| {
                !crate::prompt::is_reserved_name(a) && !crate::roster::is_contextual(a)
            });
            f.first_seen_segment = first_dialogue;
        }
        work.merge_step1(found.clone());
        attribute(engine, lang, &batch, hints, &work, &found, false).await?
    };
    let lines = crate::retelling::retelling_follows_teller(&batch, hints, lines);
    work.previous = batch
        .lines
        .iter()
        .zip(&lines)
        .zip(hints)
        .filter_map(|((line, v), hint)| {
            let cast = v.as_ref()?;
            let speaker = cast.speaker.as_ref()?;
            (cast.confidence >= 0.8 && !crate::scene::conflict(&work, speaker, hint))
                .then(|| line.segment_ids.first().map(|&id| (id, speaker.clone())))
                .flatten()
        })
        .collect();
    *roster = work;
    Ok(BatchOutcome { lines, found })
}

async fn attribute(
    engine: &dyn LlmEngine,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
    found: &[RosterEntry],
    fast: bool,
) -> Result<Vec<Option<LineCast>>, StepError> {
    let n = batch.dialogue_count();
    let mut speakers: Vec<&RosterEntry> = Vec::new();
    for e in found
        .iter()
        .filter_map(|f| roster.resolve(&f.name))
        .chain(crate::scene::candidates(roster, batch, hints))
    {
        if !crate::prompt::is_reserved_name(&e.name) && !speakers.iter().any(|v| v.name == e.name) {
            speakers.push(e);
        }
    }
    let mut names: Vec<String> = speakers.iter().map(|e| e.name.clone()).collect();
    names.push(unknown_speaker(lang).into());
    let (mut system, mut user) = lines_prompt(lang, batch, hints, &speakers);
    if fast {
        let new = if lang == Lang::En {
            "[New speaker]"
        } else {
            "[新角色]"
        };
        names.push(new.to_string());
        let rule = if lang == Lang::En {
            "If the list lacks a speaker use [New speaker]. Use the short keys s (speaker), e (emotion), i (intensity), c (confidence) in every row."
        } else {
            "名单外的人请标为[新角色]。每行只输出短字段 s（说话人）、e（情绪）、i（强度）、c（置信度）。"
        };
        system.push('\n');
        system.push_str(rule);
        user.push_str(&format!("\n+ {new}"));
    }
    let schema = crate::schema::lines_schema_with_keys(n, &names, fast);
    let max_tokens = 200 + 60 * u32::try_from(n).unwrap_or(u32::MAX / 120);
    let req = request(system, user, "casting_lines", schema, max_tokens);
    let verdicts = ask(
        engine,
        lang,
        req,
        if fast { 1 } else { MAX_ATTEMPTS },
        |raw| crate::schema::parse_lines_with_keys(raw, n, &names, fast),
    )
    .await?;
    let mut it = verdicts.into_iter();
    Ok(batch
        .lines
        .iter()
        .map(|l| match l.kind {
            LineKind::Narration => None,
            LineKind::Dialogue => it.next().map(|v| {
                let speaker = if crate::prompt::is_reserved_name(&v.speaker) {
                    None
                } else {
                    roster.resolve(&v.speaker).map(|e| e.name.clone())
                };
                LineCast {
                    confidence: if speaker.is_some() { v.confidence } else { 0.0 },
                    speaker,
                    emotion: v.emotion,
                    intensity: v.intensity,
                }
            }),
        })
        .collect())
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
    attempts: usize,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, StepError> {
    let original = req.user.clone();
    let mut last = String::new();
    for _ in 0..attempts {
        match engine.complete_json(req.clone()).await {
            Ok(raw) => match parse(&raw) {
                Ok(v) => return Ok(v),
                Err(e) => last = e,
            },
            Err(LlmError::InvalidOutput(e)) => {
                // 被截断时同样的上限重试基本还会截断：加倍
                if e == aw_cloud::TRUNCATED_MESSAGE {
                    req.max_tokens = req.max_tokens.saturating_mul(2);
                }
                last = e;
            }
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
