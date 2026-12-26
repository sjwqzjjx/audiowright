// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 同场优先复用活跃人物，其他情况使用两步调用（设计 §3.2）：第 1 步角色表 → 并进角色表 → 第 2 步逐句判定（speaker 限定为
//! 本批角色 + 已知角色 + 未知）。每步本地校验，不合格把错误附上有限次重试，仍不合格本批失败。

use crate::job::cache::{BatchCache, BatchMetrics};
use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};
use aw_project::Emotion;
use aw_text::Lang;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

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

mod open;
mod settle;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StepError {
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error("LLM 多次输出都不合格：{0}")]
    Invalid(String),
    #[error(transparent)]
    Project(#[from] aw_project::ProjectError),
    #[error("本批正文或选角范围已变更")]
    Stale,
    #[error("本批选角已达到调用上限，请续跑")]
    Budget,
    #[error("本批选角超时，请续跑")]
    Timeout,
}

/// `hints` 与 `batch.lines` 等长。不带后文；正式选角与评测用 [`cast_prepared`]。
pub async fn cast_batch(
    engine: &dyn LlmEngine,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &mut Roster,
) -> Result<BatchOutcome, StepError> {
    cast_prepared(engine, lang, batch, hints, roster, "").await
}

/// 与任务线程同一套请求：`batch` 应已由 [`crate::prepare_batch`] 处理，`following` 是它返回的只读后文。
pub async fn cast_prepared(
    engine: &dyn LlmEngine,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &mut Roster,
    following: &str,
) -> Result<BatchOutcome, StepError> {
    cast_batch_with(
        &StepRun::new(
            async |req| Ok(engine.complete_json(req).await?),
            None,
            following,
            false,
        ),
        lang,
        batch,
        hints,
        roster,
    )
    .await
}

/// 前两步（快速路径、角色表、逐句判定及其拆分）共用同一个时间窗和调用计数。
const CALL_LIMIT: u32 = 7;
/// 局部复核是可选步骤：单独计次、单独限时，失败只转人工，不占前两步的预算。
const REVIEW_CALL_LIMIT: u32 = 1;
const OUTPUT_LIMIT: u32 = 8192;
const BATCH_TIMEOUT: Duration = Duration::from_secs(180);
const REVIEW_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct StepRun<'a, S> {
    pub send: S,
    pub cache: Option<BatchCache<'a>>,
    /// 只读后文，拼在前两步每个请求的正文末尾（缓存键包含它）。
    pub following: &'a str,
    pub stats: Mutex<BatchMetrics>,
    pub extracted: Mutex<Vec<String>>,
    pub review: bool,
    timeout: Duration,
    review_timeout: Duration,
    split_key: Mutex<Option<String>>,
}

/// 超时或暂停会丢弃正在等待的 future，仍需计入这一次已经花掉的时间。
struct CallTimer<'a> {
    stats: &'a Mutex<BatchMetrics>,
    start: Instant,
    roster: bool,
    review: bool,
    retry: bool,
}

impl Drop for CallTimer<'_> {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_millis() as u64;
        let mut m = self.stats.lock().unwrap();
        if self.roster {
            m.roster_ms += ms;
        } else if self.review {
            m.review_ms += ms;
        } else {
            m.line_ms += ms;
        }
        if self.retry {
            m.retry_ms += ms;
        }
    }
}

impl<'a, S: AsyncFn(LlmJsonRequest) -> Result<String, StepError>> StepRun<'a, S> {
    pub fn new(send: S, cache: Option<BatchCache<'a>>, following: &'a str, review: bool) -> Self {
        Self {
            send,
            cache,
            following,
            stats: Default::default(),
            extracted: Default::default(),
            review,
            timeout: BATCH_TIMEOUT,
            review_timeout: REVIEW_TIMEOUT,
            split_key: Mutex::new(None),
        }
    }

    fn remaining(&self) -> u32 {
        let m = self.stats.lock().unwrap();
        CALL_LIMIT.saturating_sub(m.roster_requests + m.line_requests)
    }

    fn store(&self, stage: &str, key: &str, raw: &str) -> Result<(), StepError> {
        if let Some(cache) = &self.cache {
            let started = Instant::now();
            let saved = cache.write(stage, key, raw);
            self.stats.lock().unwrap().write_ms += started.elapsed().as_millis() as u64;
            saved?;
        }
        Ok(())
    }

    /// 整批已确认会截断时立即记住拆分方式：哪怕后半失败，续跑也不再重发整批，
    /// 已成功的一半从缓存取回。续跑仍逐个校验子结果。
    fn remember_split(&self) -> Result<(), StepError> {
        if let Some(key) = self.split_key.lock().unwrap().take() {
            self.store("casting_split", &key, "dialogue-halves-v1")?;
        }
        Ok(())
    }

    async fn call(&self, req: LlmJsonRequest, retry: bool) -> Result<String, StepError> {
        let roster = req.schema_name == "casting_roster";
        let review = req.schema_name == "casting_review";
        let exhausted = if review {
            self.stats.lock().unwrap().review_requests >= REVIEW_CALL_LIMIT
        } else {
            self.remaining() == 0
        };
        if exhausted {
            return Err(StepError::Budget);
        }
        {
            let mut m = self.stats.lock().unwrap();
            if roster {
                m.roster_requests += 1;
            } else if review {
                m.review_requests += 1;
            } else {
                m.line_requests += 1;
            }
            m.retries += u32::from(retry);
            m.input_chars += (req.user.chars().count()
                + req.system.chars().count()
                + req.schema_json.chars().count()) as u64;
        }
        let timer = CallTimer {
            stats: &self.stats,
            start: Instant::now(),
            roster,
            review,
            retry,
        };
        let response = (self.send)(req).await;
        drop(timer);
        self.stats.lock().unwrap().output_chars += response
            .as_ref()
            .map_or(0, |raw| raw.chars().count() as u64);
        response
    }
}

/// 任务线程在每次发送前校验正文，快速回退、逐句判定和重试都走同一个入口。
pub(crate) async fn cast_batch_with(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &mut Roster,
) -> Result<BatchOutcome, StepError> {
    if hints.len() != batch.lines.len() {
        return Err(StepError::Invalid("线索与本批行数不一致".into()));
    }
    let draft = tokio::time::timeout(run.timeout, cast_inner(run, lang, batch, hints, roster))
        .await
        .map_err(|_| StepError::Timeout)??;
    let Some(draft) = draft else {
        return Ok(BatchOutcome {
            lines: vec![None; batch.lines.len()],
            found: Vec::new(),
        });
    };
    finish(run, lang, hints, roster, draft).await
}

/// 前两步的结果，尚未复核、未写回角色表。
struct Draft {
    batch: Batch,
    work: Roster,
    lines: Vec<Option<LineCast>>,
    found: Vec<RosterEntry>,
}

/// 可选的局部复核在前两步的时间窗之外单独限时；任何复核失败都只把疑点转人工。
async fn finish(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    hints: &[Option<RuleHint>],
    roster: &mut Roster,
    draft: Draft,
) -> Result<BatchOutcome, StepError> {
    let Draft {
        batch,
        mut work,
        mut lines,
        found,
    } = draft;
    if run.review {
        let send = async |req| {
            tokio::time::timeout(run.review_timeout, run.call(req, false))
                .await
                .map_err(|_| StepError::Timeout)?
        };
        batch
            .review_local(&send, lang, hints, roster, &mut work, &mut lines)
            .await?;
    }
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

async fn cast_inner(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
) -> Result<Option<Draft>, StepError> {
    if batch.dialogue_count() == 0 {
        return Ok(None);
    }
    let mut batch = batch.clone();
    let fast = crate::scene::prepare(roster, &mut batch, hints);
    let mut work = roster.clone();
    let mut found = Vec::new();
    let mut result = None;
    if roster.informed {
        if let Some(mut opened) = open::at_once(run, lang, &batch, hints, roster).await? {
            settle::settle(run, lang, &batch, hints, &mut opened).await?;
            if !opened.raw.is_empty() {
                // 续跑时与角色表应答一样重放
                run.extracted.lock().unwrap().push(roster_json(&opened.raw));
            }
            (work, found) = (opened.work, opened.found);
            result = Some(opened.lines);
        }
    } else if fast {
        result = known_only(run, lang, &batch, hints, roster).await?;
    }
    let lines = if let Some(lines) = result {
        lines
    } else {
        found = match extract(run, lang, &batch, hints, &work).await {
            Err(e)
                if truncated(&e)
                    && run.remaining() >= 3
                    && let Some(parts) = split(&batch) =>
            {
                run.stats.lock().unwrap().splits += 1;
                run.remember_split()?;
                let mut items = Vec::new();
                for part in parts {
                    let from = part.start - batch.start;
                    let rows = extract(
                        run,
                        lang,
                        &part,
                        &hints[from..from + part.lines.len()],
                        &work,
                    )
                    .await?;
                    items.extend(rows);
                }
                items
            }
            other => other?,
        };
        merge_extracted(&mut work, &batch, &mut found, lang);
        match attribute(run, lang, &batch, hints, &work, &found, false).await {
            Err(e)
                if truncated(&e)
                    && run.remaining() >= 2
                    && let Some(parts) = split(&batch) =>
            {
                run.stats.lock().unwrap().splits += 1;
                run.remember_split()?;
                let mut rows = Vec::new();
                for part in parts {
                    let from = part.start - batch.start;
                    let local = &hints[from..from + part.lines.len()];
                    rows.extend(attribute(run, lang, &part, local, &work, &found, false).await?);
                }
                rows
            }
            other => other?,
        }
    };
    let lines = crate::retelling::retelling_follows_teller(&batch, hints, lines);
    Ok(Some(Draft {
        batch,
        work,
        lines,
        found,
    }))
}

/// 没有档案、但同场的人都认识时只判一次。出现新人、低把握、规则冲突或格式不兼容时
/// 返回 None，整批退回两步。
async fn known_only(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
) -> Result<Option<Vec<Option<LineCast>>>, StepError> {
    let lines = match attribute(run, lang, batch, hints, roster, &[], true).await {
        Ok(lines) => lines,
        Err(StepError::Invalid(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let sure = lines.iter().zip(hints).all(|(v, h)| {
        let Some(v) = v else { return true };
        let known = v.speaker.as_deref();
        known.is_some_and(|s| v.confidence >= 0.8 && !crate::scene::conflict(roster, s, h))
    });
    Ok(sure.then_some(lines))
}

/// 与角色表应答同一格式。
fn roster_json(entries: &[RosterEntry]) -> String {
    let rows: Vec<_> = entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "name": e.name, "aliases": e.aliases, "gender": e.gender.as_str(),
                "age": e.age.as_str(), "description": e.description,
            })
        })
        .collect();
    serde_json::json!({ "characters": rows }).to_string()
}

/// 同一批的提取顺序不是身份或优先级。稳定同分候选的次序，避免等价名单使后章请求失效。
pub(crate) fn merge_extracted(
    roster: &mut Roster,
    batch: &Batch,
    found: &mut Vec<RosterEntry>,
    lang: Lang,
) {
    found.sort_by(|a, b| a.name.cmp(&b.name));
    roster.merge_in_batch(batch, found, lang);
}

async fn attribute(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
    found: &[RosterEntry],
    fast: bool,
) -> Result<Vec<Option<LineCast>>, StepError> {
    let n = batch.dialogue_count();
    let speakers = speakers(roster, batch, hints, found);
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
    let max_tokens = (200 + 60 * u32::try_from(n).unwrap_or(u32::MAX / 120)).min(OUTPUT_LIMIT);
    let req = request(system, user, "casting_lines", schema, max_tokens);
    let verdicts = ask(run, lang, req, if fast { 1 } else { MAX_ATTEMPTS }, |raw| {
        crate::schema::parse_lines_with_keys(raw, n, &names, fast)
    })
    .await?;
    let newcomer = |v: &crate::schema::Verdict| fast && names.last() == Some(&v.speaker);
    if verdicts.iter().any(newcomer) {
        return Err(StepError::Invalid("有名单外的人".into()));
    }
    Ok(to_casts(batch, roster, verdicts, |v| {
        Some(v.speaker.clone())
    }))
}

/// 可选的说话人：本批找到的人在前，再按相关程度取角色表里的人。
fn speakers<'a>(
    roster: &'a Roster,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    found: &[RosterEntry],
) -> Vec<&'a RosterEntry> {
    let mut out: Vec<&RosterEntry> = Vec::new();
    for e in found
        .iter()
        .filter_map(|f| roster.resolve(&f.name))
        .chain(crate::scene::candidates(roster, batch, hints))
    {
        if out.len() == MAX_KNOWN_CHARACTERS {
            break;
        }
        if !crate::prompt::is_reserved_name(&e.name) && !out.iter().any(|v| v.name == e.name) {
            out.push(e);
        }
    }
    out
}

/// 逐句结果按台词顺序放回各行。`who` 给出角色表里的名字。
fn to_casts(
    batch: &Batch,
    roster: &Roster,
    verdicts: Vec<crate::schema::Verdict>,
    mut who: impl FnMut(&crate::schema::Verdict) -> Option<String>,
) -> Vec<Option<LineCast>> {
    let mut it = verdicts.into_iter();
    batch
        .lines
        .iter()
        .map(|l| match l.kind {
            LineKind::Narration => None,
            LineKind::Dialogue => it.next().map(|v| {
                let speaker = who(&v)
                    .filter(|n| !crate::prompt::is_reserved_name(n))
                    .and_then(|n| roster.resolve(&n).map(|e| e.name.clone()));
                LineCast {
                    confidence: if speaker.is_some() { v.confidence } else { 0.0 },
                    speaker,
                    emotion: v.emotion,
                    intensity: v.intensity,
                }
            }),
        })
        .collect()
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
        quick: false,
    }
}

/// 仅在一个完整台词单元前切开，前半的末尾在后半只作上下文。
fn split(batch: &Batch) -> Option<[Batch; 2]> {
    let n = batch.dialogue_count();
    if n < 2 {
        return None;
    }
    let mid = batch
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind == LineKind::Dialogue)
        .nth(n / 2)?
        .0;
    let mut left = batch.clone();
    let mut right = batch.clone();
    right.lines = left.lines.split_off(mid);
    right.start += mid;
    right
        .context
        .extend(left.lines.iter().rev().take(2).rev().cloned());
    Some([left, right])
}

fn truncated(err: &StepError) -> bool {
    matches!(err,StepError::Invalid(e) if e==aw_cloud::TRUNCATED_MESSAGE)
}

async fn extract(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
) -> Result<Vec<RosterEntry>, StepError> {
    let known = crate::scene::candidates(roster, batch, hints);
    let (system, user) = roster_prompt(lang, batch, hints, &known);
    let n = batch.dialogue_count();
    let req = request(
        system,
        user,
        "casting_roster",
        roster_schema(n),
        ROSTER_MAX_TOKENS,
    );
    ask(run, lang, req, MAX_ATTEMPTS, |json| {
        let items = parse_roster(json)?;
        if items.len() > n {
            return Err(format!("本批仅有 {n} 个台词单元，角色表超出上限"));
        }
        Ok(items)
    })
    .await
}

/// 这一批的一次判定输出不合格，已改走两步。
const TWO_STEPS: &str = "two-steps-v1";

/// 缓存以初次请求为键。重试提示不包含未经校验的模型输出；命中仍须通过本轮解析器。
async fn ask<T>(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    mut req: LlmJsonRequest,
    attempts: usize,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, StepError> {
    req.user.push_str(run.following);
    let roster = req.schema_name == "casting_roster";
    let remember = |raw: &str| {
        if roster {
            run.extracted.lock().unwrap().push(raw.to_owned());
        }
    };
    let entry = run.cache.as_ref().map(|cache| (cache, cache.key(&req)));
    if let Some((cache, key)) = &entry
        && let Some(raw) = cache.read(&req.schema_name, key)?
        && let Ok(value) = parse(&raw)
    {
        let mut m = run.stats.lock().unwrap();
        if roster {
            m.roster_hits += 1;
        } else {
            m.line_hits += 1;
        }
        remember(&raw);
        return Ok(value);
    }
    if attempts > 1
        && let Some((cache, key)) = &entry
        && cache.read("casting_split", key)?.as_deref() == Some("dialogue-halves-v1")
    {
        // 已验证过的拆分计划直接走相同的对白边界，不再次发送已知会截断的整批。
        return Err(StepError::Invalid(aw_cloud::TRUNCATED_MESSAGE.into()));
    }
    if attempts == 1
        && let Some((cache, key)) = &entry
        && cache.read("casting_split", key)?.as_deref() == Some(TWO_STEPS)
    {
        return Err(StepError::Invalid("一次判定的输出不合格".into()));
    }
    let original = req.user.clone();
    let mut last = String::new();
    for i in 0..attempts {
        match run.call(req.clone(), i > 0).await {
            Ok(raw) => match parse(&raw) {
                Ok(value) => {
                    if let Some((_, key)) = &entry {
                        run.store(&req.schema_name, key, &raw)?;
                    }
                    remember(&raw);
                    return Ok(value);
                }
                Err(e) => last = e,
            },
            Err(StepError::Llm(LlmError::InvalidOutput(e))) if e == aw_cloud::TRUNCATED_MESSAGE => {
                last = e;
                let more = req.max_tokens.saturating_mul(2).min(OUTPUT_LIMIT);
                if more <= req.max_tokens {
                    break;
                }
                req.max_tokens = more;
            }
            Err(StepError::Llm(LlmError::InvalidOutput(_))) => last = "JSON 格式错误".into(),
            // 适配层已处理 HTTP 退避，超时或限流时保留首步并暂停。
            Err(e) => return Err(e),
        }
        req.user = match lang {
            Lang::En => {
                format!("{original}\n\nYour previous output was invalid: {last}\nOutput again.")
            }
            _ => format!("{original}\n\n上一次的输出不合格：{last}\n请重新输出。"),
        };
    }
    if attempts == 1
        && let Some((_, key)) = &entry
    {
        run.store("casting_split", key, TWO_STEPS)?;
    }
    if attempts > 1 && last == aw_cloud::TRUNCATED_MESSAGE {
        *run.split_key.lock().unwrap() = entry.map(|(_, key)| key);
    }
    Err(StepError::Invalid(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn batch_timeout_cancels_hanging_attribution_and_records_elapsed_time() {
        let send = async |req: LlmJsonRequest| {
            if req.schema_name == "casting_roster" {
                Ok(r#"{"characters":[{"name":"林舟","aliases":[],"gender":"male","age":"adult","description":""}]}"#.to_owned())
            } else {
                std::future::pending().await
            }
        };
        let mut run = StepRun::new(send, None, "", false);
        run.timeout = Duration::from_millis(30);
        let line = crate::Line {
            kind: LineKind::Dialogue,
            para: 1,
            text: "“我叫林舟。”".into(),
            segment_ids: vec![1],
            note: None,
        };
        let batch = crate::make_batches(1, &[line], 4, 0).remove(0);
        let mut roster = Roster::new(vec![]);
        let result = cast_batch_with(&run, Lang::Zh, &batch, &[None], &mut roster).await;
        assert_eq!(result, Err(StepError::Timeout));
        assert!(roster.entries().is_empty());
        let stats = run.stats.into_inner().unwrap();
        assert_eq!((stats.roster_requests, stats.line_requests), (1, 1));
        assert!(stats.line_ms > 0);
    }

    #[tokio::test]
    async fn hanging_review_times_out_alone_and_keeps_the_batch() {
        let send = async |req: LlmJsonRequest| {
            match req.schema_name.as_str() {
            "casting_roster" => Ok(r#"{"characters":[
                {"name":"林舟","aliases":[],"gender":"male","age":"adult","description":""}]}"#
                .to_owned()),
            "casting_lines" => Ok(r#"{"lines":[{"speaker":"苏晴","emotion":"neutral","intensity":0.5,"confidence":0.9}]}"#.to_owned()),
            _ => std::future::pending().await,
        }
        };
        let mut run = StepRun::new(send, None, "", true);
        run.review_timeout = Duration::from_millis(30);
        let lines = [
            crate::Line {
                kind: LineKind::Narration,
                para: 1,
                text: "林舟说：".into(),
                segment_ids: vec![1],
                note: None,
            },
            crate::Line {
                kind: LineKind::Dialogue,
                para: 1,
                text: "“开门。”".into(),
                segment_ids: vec![2],
                note: None,
            },
        ];
        let batch = crate::make_batches(1, &lines, 4, 0).remove(0);
        let hints = crate::rule_hints(&batch.lines, Lang::Zh);
        let mut roster = Roster::new(crate::parse_roster(
            r#"{"characters":[{"name":"苏晴","aliases":[],"gender":"female","age":"adult","description":""}]}"#,
        ).unwrap());
        let out = cast_batch_with(&run, Lang::Zh, &batch, &hints, &mut roster)
            .await
            .unwrap();
        let cast = out.lines[1].as_ref().unwrap();
        assert_eq!(cast.speaker.as_deref(), Some("苏晴"));
        assert!(cast.confidence < 0.8);
        let review = &roster.local_reviews()[0];
        assert!(review.manual);
        assert_eq!(review.failed, Some("复核超时"));
        assert_eq!(run.stats.into_inner().unwrap().review_requests, 1);
    }
}
