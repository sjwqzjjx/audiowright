// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务线程：读章 → 分批 → 逐批两步调用 → 存草稿、推进游标、推进度；
//! 批失败 / 暂停 → Paused（游标停在这一批）；取消 → 清空；全部完成 → PendingReview。
//! 同时判几章见 `schedule`。先建全书角色档案（见 `dossier`），再逐章判定；每章只依赖档案和本章正文，进度各自独立。
//! 正文改动只让所在章失效：在飞批写回被拒后重读正文，按批核验连续前缀，受影响的请求重新选角。

use super::cache::{BatchCache, BatchMetrics, digest, pipeline_version};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aw_cloud::{LlmEngine, LlmError};
use aw_project::{BatchTarget, CastingState, DraftCharacter, DraftLine, Project, ProjectError};
use aw_text::Lang;
use tokio::sync::mpsc;

use super::{CastingEvent, CastingListener, Command, RecentLine, SavedPlan};
use crate::dossier::cast::Cast;
use crate::lock::CastingLock;
use crate::step::{StepError, StepRun, cast_batch_with};
use crate::{Batch, LineKind, Roster, RuleHint, unknown_speaker};

const RECENT_LINES: usize = 5;
const RECENT_CHARS: usize = 30;
/// 一次读一章的句子上限（章再长也一次读完）。
const MAX_SEGMENTS_PER_CHAPTER: u32 = u32::MAX;

pub(super) mod evidence;
mod people;
mod schedule;

use schedule::{Pass, Run};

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
    /// 最多同时判几章。被限流后降为 1，本次任务不再升回。
    limit: Cell<usize>,
}

/// 一批之后循环怎么走。`Continue` 带上本批最近几句（进度事件用）；
/// `Stale` 表示这一章在请求途中被改，旧答案已被拒绝。
enum Flow {
    Continue(Vec<RecentLine>),
    Restored,
    Stale,
    /// 被服务商限流。
    Limited(String),
    Failed(String),
    Stop,
}

/// 正在判的一章。角色表从档案的干净副本开始，章内新发现的人只留在本章。
struct Chapter {
    id: i64,
    epoch: i64,
    locks: String,
    roster: Roster,
    /// 已核对过或存下的批数。
    done: usize,
    /// 开始时库里已有的批数。
    saved: usize,
    /// 角色表的起点，以及已写进草稿的内容。
    written: HashMap<String, DraftCharacter>,
    base: HashMap<String, DraftCharacter>,
    prefix: String,
    /// 上一批存下的时刻，用来算两批之间等了多久。
    queued: Instant,
}

impl Worker {
    pub(super) fn new(
        project: Project,
        lock: CastingLock,
        plan: SavedPlan,
        engine: Arc<dyn LlmEngine>,
        listener: Arc<dyn CastingListener>,
    ) -> Self {
        let limit = engine.parallel().clamp(1, aw_cloud::MAX_PARALLEL);
        Self {
            limit: Cell::new(limit),
            project,
            lock: Mutex::new(Some(lock)),
            plan,
            engine,
            listener,
            metrics: Default::default(),
            review_ms: Default::default(),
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

    async fn chapter(
        &self,
        run: &Run<'_>,
        cast: &Cast,
        order: usize,
        id: i64,
    ) -> Result<Pass, ProjectError> {
        let epoch = self.project.chapter_casting_epoch(id)?;
        let locks = self.project.casting_locks(id)?;
        let text = ChapterText::load(&self.project, id)?;
        let plan = self
            .plan
            .chapter(&self.project, &text, run.lang, &run.names)?;
        let total = plan.batches.len();
        let body: String = text.lines.iter().map(|l| l.text.as_str()).collect();
        let roster = cast.chapter(id, &body);
        let base = by_name(draft_characters(&roster));
        let mut ch = Chapter {
            id,
            epoch,
            locks,
            done: 0,
            saved: self.project.casting_chapter_plan_len(id)? as usize,
            written: by_name(self.project.casting_draft_characters_in(id)?),
            base,
            queued: Instant::now(),
            // 档案内容变了，没判完的章从头核对；请求内容没变的批直接用缓存
            prefix: digest((
                pipeline_version(),
                self.plan.review,
                &run.namespace,
                &cast.digest,
            )),
            roster,
        };
        run.note(id, ch.saved, total);
        let mut prior: HashMap<u32, Vec<DraftLine>> = HashMap::new();
        for row in self.project.casting_drafts_in(Some(id))? {
            prior.entry(row.batch_no).or_default().push(row);
        }
        if ch.saved == 0 && !(prior.is_empty() && ch.written.is_empty()) {
            self.rewind(run, &mut ch)?;
        }
        for item in &plan.batches {
            // 让别的章和命令有机会先走
            tokio::task::yield_now().await;
            if run.stopped() {
                return Ok(Pass::Stopped);
            }
            if run.must_yield(order, self.limit.get()) {
                return Ok(Pass::Yield);
            }
            let batch = &item.batch;
            let hints = &plan.hints[batch.start..batch.start + batch.lines.len()];
            let old = prior.remove(&batch.no).unwrap_or_default();
            // 按发请求时的章数判断：一起被限流的几章都要在单独一章时再试一次
            let crowded = self.limit.get() > 1;
            match self.one_batch(run, &mut ch, item, hints, &old).await? {
                Flow::Stop => return Ok(Pass::Stopped),
                Flow::Stale => return Ok(Pass::Restart),
                Flow::Limited(_) if crowded => {
                    self.limit.set(1);
                    return Ok(Pass::Yield);
                }
                Flow::Limited(reason) | Flow::Failed(reason) => return Ok(Pass::Failed(reason)),
                Flow::Restored => {
                    ch.done += 1;
                    // 角色表是跨批汇总，重放完整个成功前缀后才能核对。
                    if ch.done == ch.saved && by_name(ch.changes()) != ch.written {
                        self.rewind(run, &mut ch)?;
                    }
                }
                Flow::Continue(recent) => {
                    ch.done += 1;
                    run.note(id, ch.done, total);
                    let (done, all) = run.totals();
                    self.listener.on_event(CastingEvent::Progress {
                        done_batches: count(done),
                        total_batches: count(all),
                        recent,
                    });
                }
            }
        }
        if ch.done < ch.saved {
            self.rewind(run, &mut ch)?;
        }
        if !self
            .project
            .finish_casting_chapter(id, ch.epoch, &ch.locks)?
        {
            return Ok(Pass::Restart);
        }
        Ok(Pass::Done)
    }

    /// 这一章只留已核对的批，其余撤下重判。
    fn rewind(&self, run: &Run<'_>, ch: &mut Chapter) -> Result<(), ProjectError> {
        let chars = ch.changes();
        self.project
            .rewind_casting_chapter(run.scope_json, ch.id, count(ch.done), &chars)?;
        ch.written = by_name(chars);
        ch.saved = ch.done;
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
        run: &Run<'_>,
        ch: &mut Chapter,
        item: &PlannedBatch<'_>,
        hints: &[Option<RuleHint>],
        old: &[DraftLine],
    ) -> Result<Flow, ProjectError> {
        let batch = &item.batch;
        let locks = ch.locks.clone();
        let at = BatchTarget {
            chapter_id: ch.id,
            epoch: ch.epoch,
            next_batch: Some(batch.no + 1),
        };
        let current = || {
            Ok::<_, ProjectError>(
                self.project.casting_batch_is_current(at, run.scope_json)?
                    && self.project.casting_locks(at.chapter_id)? == locks,
            )
        };
        // 纯恢复只读清单，章末统一核对版本。发送和落库仍分别检查在飞编辑。
        let (key, input) = self
            .plan
            .batch_keys(&run.namespace, &ch.prefix, item, hints);
        if ch.done < ch.saved {
            if let Some((signature, raw)) =
                self.project.casting_checkpoint(at.chapter_id, batch.no)?
                && checkpoint(&input, old, &raw) == signature
                && restore(&mut ch.roster, batch, &raw, at.epoch, run.lang)
            {
                ch.prefix = signature;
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
            self.rewind(run, ch)?;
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
        let queued = ch.queued.elapsed().as_millis() as u64;
        let (result, service) = aw_cloud::measure_llm(async {
            tokio::select! {
                biased;
                ()=run.until_stopped()=>None,
                result=cast_batch_with(&steps,run.lang,batch,hints,&mut ch.roster)=>Some(result),
            }
        })
        .await;
        let mut stats = steps.stats.into_inner().unwrap();
        stats.chapter_id = batch.chapter_id;
        stats.batch_no = batch.no;
        stats.queue_ms = queued;
        stats.service = service;
        let outcome = match result {
            Some(Ok(o)) => o,
            other => {
                self.record(stats);
                return Ok(match other {
                    Some(Err(StepError::Stale)) => Flow::Stale,
                    Some(Err(e @ StepError::Llm(LlmError::RateLimited { .. }))) => {
                        Flow::Limited(e.to_string())
                    }
                    Some(Err(e)) => Flow::Failed(e.to_string()),
                    _ => Flow::Stop,
                });
            }
        };
        let mut lines = draft_lines(batch, hints, &outcome.lines, &ch.roster);
        lines.sort_by_key(|l| l.segment_id);
        let chars: Vec<_> = if outcome.found.is_empty() {
            Vec::new()
        } else {
            ch.changes()
                .into_iter()
                .filter(|c| ch.written.get(&c.name) != Some(c))
                .collect()
        };
        let raw = evidence::snapshot(
            steps.extracted.into_inner().unwrap(),
            &ch.roster,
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
            Some((run.scope_json, &locks, &signature, &raw)),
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
        ch.prefix = signature;
        for c in chars {
            ch.written.insert(c.name.clone(), c);
        }
        ch.queued = Instant::now();
        Ok(Flow::Continue(recent(run.lang, batch, &outcome.lines)))
    }
}

impl SavedPlan {
    /// 人工确认标记里用的角色名。
    fn names(&self, project: &Project) -> Result<HashMap<i64, String>, ProjectError> {
        let all = project.characters()?;
        Ok(all.into_iter().map(|c| (c.id, c.name)).collect())
    }

    /// 应答缓存的前缀。不含范围和角色表：同一章单独选和全书选可以共用，
    /// 相关的人写在请求内容里，改一个人不会让全书重发。
    fn namespace(&self, lang: Lang) -> String {
        digest((
            self.version,
            &self.model,
            self.config.batch_dialogue,
            self.config.context_lines,
            format!("{lang:?}"),
        ))
    }

    fn batch_keys(
        &self,
        namespace: &str,
        prefix: &str,
        item: &PlannedBatch<'_>,
        hints: &[Option<RuleHint>],
    ) -> (String, String) {
        let batch = &item.batch;
        let key = digest((
            namespace,
            batch.chapter_id,
            self.reruns.get(&batch.chapter_id),
            &item.content,
            &item.following,
            format!("{hints:?}"),
        ));
        let input = digest((prefix, &key, &item.identity, batch.no));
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

/// “输入:结果”。续跑两半都核对；判完的章只核对结果那一半。
fn checkpoint(input: &str, lines: &[DraftLine], raw: &str) -> String {
    format!("{input}:{}", body_digest(lines, raw))
}

fn body_digest(lines: &[DraftLine], raw: &str) -> String {
    digest((format!("{lines:?}"), raw))
}

fn by_name(characters: Vec<DraftCharacter>) -> HashMap<String, DraftCharacter> {
    characters
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect()
}

impl Chapter {
    /// 章内新发现的人，以及档案里的人多出来的别名。
    fn changes(&self) -> Vec<DraftCharacter> {
        draft_characters(&self.roster)
            .into_iter()
            .filter(|c| self.base.get(&c.name) != Some(c))
            .collect()
    }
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
    roster: &Roster,
) -> Vec<DraftLine> {
    let mut out = Vec::new();
    for ((line, hint), cast) in batch.lines.iter().zip(hints).zip(casts) {
        let Some(cast) = cast else { continue };
        let rule = hint.as_ref().and_then(|h| h.candidate.clone());
        let person_id = cast
            .speaker
            .as_deref()
            .and_then(|n| roster.entries().iter().find(|e| e.name == n))
            .and_then(|e| e.person_id);
        for &segment_id in &line.segment_ids {
            out.push(DraftLine {
                person_id,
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

/// 角色表的内容，写草稿时只存与起点不同的部分。
fn draft_characters(roster: &Roster) -> Vec<DraftCharacter> {
    roster
        .entries()
        .iter()
        .map(|e| DraftCharacter {
            person_id: e.person_id,
            name: e.name.clone(),
            // 限定在本章的称呼不存成别名
            aliases: e
                .aliases
                .iter()
                .filter(|a| !roster.is_local(a))
                .cloned()
                .collect(),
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
