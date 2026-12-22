// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务线程：读章 → 分批 → 逐批两步调用 → 存草稿、推进游标、推进度；
//! 批失败 / 暂停 → Paused（游标停在这一批）；取消 → 清空；全部完成 → PendingReview。
//! 正文改动只让所在章失效：在飞批写回被拒后重读正文，按批核验连续前缀，受影响的请求重新选角。

use super::cache::{BatchCache, BatchMetrics, digest, pipeline_version};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aw_cloud::LlmEngine;
use aw_project::{
    BatchTarget, CastingState, ChapterInfo, DraftCharacter, DraftLine, Project, ProjectError,
};
use aw_text::Lang;
use tokio::sync::mpsc;

use super::{CastingEvent, CastingListener, CastingScope, Command, RecentLine, SavedPlan};
use crate::lock::CastingLock;
use crate::step::{StepError, StepRun, cast_batch_with};
use crate::{Batch, LineKind, Roster, RuleHint, unknown_speaker};

const RECENT_LINES: usize = 5;
const RECENT_CHARS: usize = 30;
/// 一次读一章的句子上限（章再长也一次读完）。
const MAX_SEGMENTS_PER_CHAPTER: u32 = u32::MAX;

pub(super) mod evidence;

/// 生成批次和审核证据时共用同一份未过滤的正文。已锁句也可以作为证据。
pub(super) struct ChapterText {
    pub id: i64,
    pub segs: Vec<aw_project::SegmentInfo>,
    pub lines: Vec<crate::Line>,
    pub boundaries: Vec<i64>,
}

impl ChapterText {
    pub(super) fn load(project: &Project, id: i64) -> Result<Self, ProjectError> {
        let boundaries = project.scene_boundaries(id)?;
        let segs = project.segments(id, 0, MAX_SEGMENTS_PER_CHAPTER)?;
        let lines = crate::line::lines_from_segments_with_boundaries(&segs, &boundaries);
        Ok(Self {
            id,
            segs,
            lines,
            boundaries,
        })
    }
}

struct PlannedBatch<'a> {
    source: &'a [crate::Line],
    batch: Batch,
    following: String,
    content: String,
    identity: String,
}

struct ChapterPlan<'a> {
    hints: Vec<Option<RuleHint>>,
    batches: Vec<PlannedBatch<'a>>,
}

pub(crate) struct Worker {
    project: Project,
    /// 发终态事件（暂停、待审核、取消）前先放锁：监听器收到事件就能立刻应用 / 放弃 / 续跑。
    lock: Mutex<Option<CastingLock>>,
    plan: SavedPlan,
    engine: Arc<dyn LlmEngine>,
    listener: Arc<dyn CastingListener>,
    pub(super) metrics: Arc<Mutex<Vec<BatchMetrics>>>,
    pub(super) review_ms: Arc<AtomicU64>,
    queued: Mutex<Instant>,
}

/// 一批之后循环怎么走。`Continue` 带上本批最近几句（进度事件用）；
/// `Stale` 表示这一章在请求途中被改，旧答案已被拒绝。
enum Flow {
    Continue(Vec<RecentLine>),
    Restored,
    Stale,
    Stop,
}

/// 一遍跑下来的结果。
enum Pass {
    Done,
    /// 有章在请求途中被改：重读任务与正文再跑。
    Restart,
    /// 已暂停、取消或停止。
    Stopped,
}

/// 一遍里跨章共用的状态。
struct Run<'a> {
    rx: &'a mut mpsc::UnboundedReceiver<Command>,
    scope_json: &'a str,
    lang: Lang,
    roster: Roster,
    done: usize,
    total: usize,
    saved: usize,
    written: HashMap<String, DraftCharacter>,
    inputs: Inputs,
}

struct Inputs {
    names: HashMap<i64, String>,
    prefix: String,
    namespace: String,
}

impl Worker {
    pub(super) fn new(
        project: Project,
        lock: CastingLock,
        plan: SavedPlan,
        engine: Arc<dyn LlmEngine>,
        listener: Arc<dyn CastingListener>,
    ) -> Self {
        Self {
            project,
            lock: Mutex::new(Some(lock)),
            plan,
            engine,
            listener,
            metrics: Default::default(),
            review_ms: Default::default(),
            queued: Mutex::new(Instant::now()),
        }
    }

    fn release_lock(&self) {
        if let Ok(mut l) = self.lock.lock() {
            l.take();
        }
    }

    pub fn fail_to_start(&self, reason: &str) {
        self.pause_with(reason);
    }

    fn pause_with(&self, reason: &str) {
        // 写库失败时任务行停在 Running，之后读成已暂停，同样可以续跑
        let _ = self
            .project
            .update_casting_job(CastingState::Paused, None, Some(reason));
        self.release_lock();
        self.listener.on_event(CastingEvent::Paused {
            reason: reason.to_string(),
        });
    }

    pub async fn run(self, mut rx: mpsc::UnboundedReceiver<Command>) {
        if let Err(e) = self.run_inner(&mut rx).await {
            self.pause_with(&e.to_string());
        }
    }

    async fn run_inner(
        &self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), ProjectError> {
        // 范围或正文变化后，重读任务和正文，从已保存的游标接着跑。
        while let Pass::Restart = self.pass(rx).await? {}
        Ok(())
    }

    fn finish(&self, scope_json: &str, chapters: &[i64]) -> Result<Pass, ProjectError> {
        // 先统计审核内容，避免在状态切换与发布事件之间再扫描整书草稿。
        let start = Instant::now();
        let review = super::review::review(&self.project)?;
        self.review_ms
            .fetch_add(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        let new = review
            .characters
            .iter()
            .filter(|c| c.existing_id.is_none())
            .count();
        // 旧列表看不到本轮新打开的章。范围变化或又有补跑时，放弃本轮统计。
        let book = matches!(self.plan.scope, CastingScope::Book).then_some(chapters);
        if !self.project.finish_casting_if_current(scope_json, book)? {
            return Ok(Pass::Restart);
        }
        self.release_lock();
        self.listener.on_event(CastingEvent::ReadyForReview {
            new_characters: count(new),
            merge_suggestions: count(review.merge_suggestions.len()),
        });
        Ok(Pass::Done)
    }

    /// 从已有永久身份开始，按书中顺序验证成功前缀。只在进入某章时读取这一章的正文。
    async fn pass(&self, rx: &mut mpsc::UnboundedReceiver<Command>) -> Result<Pass, ProjectError> {
        let lang = self.project.book()?.language;
        let chapters = self.chapter_ids(&self.project.chapters()?);
        let job = self
            .project
            .casting_job()?
            .ok_or_else(|| ProjectError::Invalid("选角任务不见了".into()))?;
        if job.state != CastingState::Running
            || super::saved_scope(&job).as_ref() != Some(&self.plan.scope)
        {
            return Err(ProjectError::Invalid("选角任务已失效或范围已变更".into()));
        }
        let counts = self.project.casting_dialogue_counts()?;
        let estimate = |id: &i64| {
            (counts.get(id).copied().unwrap_or_default() as usize)
                .div_ceil(self.plan.config.batch_dialogue.max(1))
        };
        let (roster, inputs) = self.plan.initial(&self.project, lang)?;
        let mut run = Run {
            rx,
            scope_json: &job.scope_json,
            lang,
            roster,
            done: 0,
            total: chapters.iter().map(estimate).sum(),
            saved: self.project.casting_plan_len()? as usize,
            written: self
                .project
                .casting_draft_characters()?
                .into_iter()
                .map(|c| (c.name.clone(), c))
                .collect(),
            inputs,
        };
        if run.saved == 0 && (job.cursor_chapter.is_some() || !run.written.is_empty()) {
            self.rewind(&mut run)?;
        }
        let redo = self.project.casting_redo_chapters()?;
        for &id in &chapters {
            if let Ok(cmd) = run.rx.try_recv() {
                self.command(Some(cmd))?;
                return Ok(Pass::Stopped);
            }
            let epoch = self.project.chapter_casting_epoch(id)?;
            let locks = self.project.casting_locks(id)?;
            let text = ChapterText::load(&self.project, id)?;
            let plan = self
                .plan
                .chapter(&self.project, &text, lang, &run.inputs.names)?;
            run.total = run.total.saturating_sub(estimate(&id)) + plan.batches.len();
            let mut prior: HashMap<u32, Vec<DraftLine>> = HashMap::new();
            if run.done < run.saved {
                for row in self.project.casting_drafts_in(Some(id))? {
                    prior.entry(row.batch_no).or_default().push(row);
                }
            }
            for item in &plan.batches {
                if let Ok(cmd) = run.rx.try_recv() {
                    self.command(Some(cmd))?;
                    return Ok(Pass::Stopped);
                }
                let batch = &item.batch;
                let hints = &plan.hints[batch.start..batch.start + batch.lines.len()];
                let at = BatchTarget {
                    chapter_id: id,
                    epoch,
                    next_batch: Some(batch.no + 1),
                };
                let old = prior.remove(&batch.no).unwrap_or_default();
                match self
                    .one_batch(&mut run, item, hints, at, &locks, &old)
                    .await?
                {
                    Flow::Stop => return Ok(Pass::Stopped),
                    Flow::Stale => return Ok(Pass::Restart),
                    Flow::Restored => {
                        run.done += 1;
                        // 角色表是跨批汇总，只有重建完整个成功前缀后才能核对。
                        if run.done == run.saved {
                            let chars = draft_characters(&run.roster);
                            if job.cursor_chapter != Some(id)
                                || job.cursor_batch != batch.no + 1
                                || chars.len() != run.written.len()
                                || chars.iter().any(|c| run.written.get(&c.name) != Some(c))
                            {
                                self.rewind(&mut run)?;
                            }
                        }
                    }
                    Flow::Continue(recent) => {
                        run.done += 1;
                        self.listener.on_event(CastingEvent::Progress {
                            done_batches: count(run.done),
                            total_batches: count(run.total.max(run.done)),
                            recent,
                        });
                    }
                }
            }
            if self.project.chapter_casting_epoch(id)? != epoch
                || self.project.casting_locks(id)? != locks
                || (redo.contains(&id) && !self.project.finish_casting_redo(id, epoch)?)
            {
                return Ok(Pass::Restart);
            }
        }
        if run.done < run.saved {
            self.rewind(&mut run)?;
        }
        self.finish(&job.scope_json, &chapters)
    }

    fn rewind(&self, run: &mut Run<'_>) -> Result<(), ProjectError> {
        let chars = if run.done == 0 {
            Vec::new()
        } else {
            draft_characters(&run.roster)
        };
        self.project
            .rewind_casting(run.scope_json, count(run.done), &chars)?;
        run.written = chars.into_iter().map(|c| (c.name.clone(), c)).collect();
        run.saved = run.done;
        Ok(())
    }

    fn record(&self, stats: BatchMetrics) {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(stats);
    }

    async fn one_batch(
        &self,
        run: &mut Run<'_>,
        item: &PlannedBatch<'_>,
        hints: &[Option<RuleHint>],
        at: BatchTarget,
        locks: &str,
        old: &[DraftLine],
    ) -> Result<Flow, ProjectError> {
        let batch = &item.batch;
        let current = || {
            Ok::<_, ProjectError>(
                self.project.casting_batch_is_current(at, run.scope_json)?
                    && self.project.casting_locks(at.chapter_id)? == locks,
            )
        };
        // 纯恢复只读清单，章末统一核对版本。发送和落库仍分别检查在飞编辑。
        let (key, input) = self.plan.batch_keys(&run.inputs, item, hints);
        if run.done < run.saved {
            if let Some((signature, raw)) =
                self.project
                    .casting_checkpoint(count(run.done), at.chapter_id, batch.no)?
                && checkpoint(&input, old, &raw) == signature
                && restore(&mut run.roster, batch, &raw, at.epoch, run.lang)
            {
                run.inputs.prefix = signature;
                self.record(BatchMetrics {
                    chapter_id: batch.chapter_id,
                    batch_no: batch.no,
                    completed: true,
                    restored: true,
                    ..Default::default()
                });
                return Ok(Flow::Restored);
            }
            if !current()? {
                return Ok(Flow::Stale);
            }
            self.rewind(run)?;
        }
        let send = async |req| {
            if !current()? {
                return Err(StepError::Stale);
            }
            let response = self.engine.complete_json(req).await;
            if !current()? {
                return Err(StepError::Stale);
            }
            Ok(response?)
        };
        let cache = BatchCache {
            project: &self.project,
            input: &key,
        };
        let steps = StepRun::new(send, Some(cache), &item.following, self.plan.review);
        let queued = self.queued.lock().unwrap().elapsed().as_millis() as u64;
        let (result, service) = aw_cloud::measure_llm(async {
            tokio::select! {
                biased;
                cmd=run.rx.recv()=>Err(cmd),
                result=cast_batch_with(&steps,run.lang,batch,hints,&mut run.roster)=>Ok(result),
            }
        })
        .await;
        let mut stats = steps.stats.into_inner().unwrap();
        stats.chapter_id = batch.chapter_id;
        stats.batch_no = batch.no;
        stats.queue_ms = queued;
        stats.service = service;
        let outcome = match result {
            Ok(Ok(o)) => o,
            other => {
                self.record(stats);
                match other {
                    Err(cmd) => return self.command(cmd),
                    Ok(Err(StepError::Stale)) => return Ok(Flow::Stale),
                    Ok(Err(e)) => {
                        self.pause_with(&e.to_string());
                        return Ok(Flow::Stop);
                    }
                    _ => unreachable!(),
                }
            }
        };
        let mut lines = draft_lines(batch, hints, &outcome.lines);
        lines.sort_by_key(|l| l.segment_id);
        let chars: Vec<_> = if outcome.found.is_empty() {
            Vec::new()
        } else {
            draft_characters(&run.roster)
                .into_iter()
                .filter(|c| run.written.get(&c.name) != Some(c))
                .collect()
        };
        let raw = evidence::snapshot(
            steps.extracted.into_inner().unwrap(),
            &run.roster,
            item,
            &outcome.lines,
            at.epoch,
        )?;
        let signature = checkpoint(&input, &lines, &raw);
        let start = Instant::now();
        let saved = self.project.save_signed_casting_batch(
            &lines,
            &chars,
            at,
            Some((run.scope_json, locks, count(run.done), &signature, &raw)),
        );
        stats.write_ms += start.elapsed().as_millis() as u64;
        stats.completed = matches!(saved, Ok(true));
        if stats.completed {
            stats.character_writes = count(chars.len());
        }
        self.record(stats);
        if !saved? {
            return Ok(Flow::Stale);
        }
        run.inputs.prefix = signature;
        for c in chars {
            run.written.insert(c.name.clone(), c);
        }
        *self.queued.lock().unwrap() = Instant::now();
        match run.rx.try_recv() {
            Ok(cmd) => self.command(Some(cmd)),
            Err(_) => Ok(Flow::Continue(recent(run.lang, batch, &outcome.lines))),
        }
    }

    fn command(&self, cmd: Option<Command>) -> Result<Flow, ProjectError> {
        match cmd {
            Some(Command::Cancel) => {
                self.project.discard_casting()?;
                self.release_lock();
                self.listener.on_event(CastingEvent::Cancelled);
            }
            Some(Command::Pause) => self.pause_with("已暂停"),
            Some(Command::Shutdown(reply)) => {
                self.pause_with("已停止");
                if let Some(r) = reply {
                    let _ = r.send(());
                }
            }
            None => self.pause_with("已停止"),
        }
        Ok(Flow::Stop)
    }

    fn chapter_ids(&self, chapters: &[ChapterInfo]) -> Vec<i64> {
        match &self.plan.scope {
            // 整书只取朗读章：前置 / 后置页（默认不朗读）不发给 LLM，与导入时的台词统计同口径
            CastingScope::Book => chapters
                .iter()
                .filter(|c| c.narrate)
                .map(|c| c.id)
                .collect(),
            CastingScope::Chapters(ids) => chapters
                .iter()
                .map(|c| c.id)
                .filter(|id| ids.contains(id))
                .collect(),
        }
    }
}

impl SavedPlan {
    fn initial(&self, project: &Project, lang: Lang) -> Result<(Roster, Inputs), ProjectError> {
        let people = project.characters()?;
        let names = people.iter().map(|c| (c.id, c.name.clone())).collect();
        let roster = Roster::new(
            people
                .into_iter()
                .filter(|c| !c.is_narrator)
                .map(|c| crate::RosterEntry {
                    name: c.name,
                    aliases: c.aliases,
                    gender: c.gender,
                    age: c.age,
                    description: c.description,
                    existing_id: Some(c.id),
                    first_seen_segment: None,
                })
                .collect(),
        );
        let namespace = digest((
            self.version,
            &self.model,
            format!("{:?}", self.scope),
            self.config.batch_dialogue,
            self.config.context_lines,
            format!("{lang:?}"),
            format!("{:?}", roster.entries()),
        ));
        let prefix = digest((pipeline_version(), self.review, &namespace));
        Ok((
            roster,
            Inputs {
                names,
                namespace,
                prefix,
            },
        ))
    }

    fn batch_keys(
        &self,
        inputs: &Inputs,
        item: &PlannedBatch<'_>,
        hints: &[Option<RuleHint>],
    ) -> (String, String) {
        let batch = &item.batch;
        let key = digest((
            &inputs.namespace,
            batch.chapter_id,
            self.reruns.get(&batch.chapter_id),
            &item.content,
            &item.following,
            format!("{hints:?}"),
        ));
        let input = digest((&inputs.prefix, &key, &item.identity, batch.no));
        (key, input)
    }

    fn chapter<'a>(
        &self,
        project: &Project,
        text: &'a ChapterText,
        lang: Lang,
        names: &HashMap<i64, String>,
    ) -> Result<ChapterPlan<'a>, ProjectError> {
        let id = text.id;
        let (lines, segs, boundaries) = (&text.lines, &text.segs, &text.boundaries);
        let identities = project.casting_text_ids(id)?;
        let batches = crate::batch::make_batches_with_boundaries(
            id,
            lines,
            self.config.batch_dialogue,
            self.config.context_lines,
            boundaries,
        );
        let mut hints = crate::rules::rule_hints_with_boundaries(lines, lang, boundaries);
        let data: HashMap<_, _> = segs.iter().map(|s| (s.id, s)).collect();
        let mut planned = Vec::with_capacity(batches.len());
        for mut batch in batches {
            let mut content = Vec::new();
            let mut identity = Vec::new();
            for line in batch.context.iter().chain(&batch.lines) {
                for &sid in &line.segment_ids {
                    let seg = data[&sid];
                    let speaker = seg.speaker_locked.then_some(seg.character_id);
                    let name = speaker
                        .flatten()
                        .and_then(|i| names.get(&i))
                        .map(String::as_str);
                    content.push((&seg.text_raw, speaker, name));
                    identity.push((sid, identities.get(&sid)));
                }
            }
            // 与评测共用：后文、人工确认标记、锁定句剔除和线索清理。
            let following =
                crate::prepare_batch(&mut batch, lines, boundaries, lang, &mut hints, &|sid| {
                    let seg = data.get(&sid)?;
                    seg.speaker_locked
                        .then(|| seg.character_id.and_then(|i| names.get(&i)).cloned())
                });
            let shape: Vec<_> = batch
                .context
                .iter()
                .chain(&batch.lines)
                .map(|l| (l.kind, l.para, &l.text, &l.note))
                .collect();
            let content = digest((content, batch.context.len(), shape));
            planned.push(PlannedBatch {
                source: &lines[batch.start - batch.context.len()..batch.start + batch.lines.len()],
                batch,
                content,
                identity: digest(identity),
                following,
            });
        }
        Ok(ChapterPlan {
            hints,
            batches: planned,
        })
    }
}

fn checkpoint(input: &str, lines: &[DraftLine], raw: &str) -> String {
    digest((input, format!("{lines:?}"), raw))
}

/// 原始提取应答经本轮校验后按原顺序重放，恢复跨批别名证据与上一轮可信发言。
fn restore(roster: &mut Roster, batch: &Batch, raw: &str, epoch: i64, lang: Lang) -> bool {
    let Some(evidence::Snapshot(responses, previous, _)) = evidence::decode(raw, epoch) else {
        return false;
    };
    let mut found = Vec::new();
    for response in responses {
        let Ok(items) = crate::parse_roster(&response) else {
            return false;
        };
        found.extend(items);
    }
    if found.len() > batch.dialogue_count() {
        return false;
    }
    crate::step::merge_extracted(roster, batch, &mut found, lang);
    roster.last_review = None;
    roster.review_transient = false;
    roster.review_records.clear();
    roster.previous = previous;
    true
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn draft_lines(
    batch: &Batch,
    hints: &[Option<RuleHint>],
    casts: &[Option<crate::LineCast>],
) -> Vec<DraftLine> {
    let mut out = Vec::new();
    for ((line, hint), cast) in batch.lines.iter().zip(hints).zip(casts) {
        let Some(cast) = cast else { continue };
        let rule = hint.as_ref().and_then(|h| h.candidate.clone());
        for &segment_id in &line.segment_ids {
            out.push(DraftLine {
                segment_id,
                speaker_name: cast.speaker.clone(),
                emotion: cast.emotion,
                intensity: cast.intensity,
                confidence: cast.confidence,
                rule_candidate: rule.clone(),
                batch_no: batch.no,
            });
        }
    }
    out
}

/// 全部角色（含已有角色：它们可能多了别名）都存进草稿角色表。
fn draft_characters(roster: &Roster) -> Vec<DraftCharacter> {
    roster
        .entries()
        .iter()
        .map(|e| DraftCharacter {
            name: e.name.clone(),
            aliases: e.aliases.clone(),
            gender: e.gender,
            age: e.age,
            description: e.description.clone(),
            first_seen_segment: e.first_seen_segment,
            merge_into: roster
                .mutual()
                .iter()
                .filter(|(from, _)| *from == e.name)
                .map(|(_, into)| into.clone())
                .collect(),
        })
        .collect()
}

/// 本批最后至多 5 句台词：（说话人，台词前 30 字）。
fn recent(lang: Lang, batch: &Batch, casts: &[Option<crate::LineCast>]) -> Vec<RecentLine> {
    let mut out: Vec<RecentLine> = batch
        .lines
        .iter()
        .zip(casts)
        .filter(|(l, _)| l.kind == LineKind::Dialogue)
        .rev()
        .take(RECENT_LINES)
        .map(|(l, c)| RecentLine {
            speaker: c
                .as_ref()
                .and_then(|c| c.speaker.clone())
                .unwrap_or_else(|| unknown_speaker(lang).to_string()),
            text: l.text.chars().take(RECENT_CHARS).collect(),
        })
        .collect();
    out.reverse();
    out
}
