// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务线程：读章 → 分批 → 逐批两步调用 → 存草稿、推进游标、推进度；
//! 批失败 / 暂停 → Paused（游标停在这一批）；取消 → 清空；全部完成 → PendingReview。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aw_cloud::LlmEngine;
use aw_project::{CastingState, DraftCharacter, DraftLine, Project, ProjectError};
use aw_text::Lang;
use tokio::sync::mpsc;

use super::{CastingConfig, CastingEvent, CastingListener, CastingScope, Command, RecentLine};
use crate::lock::CastingLock;
use crate::{
    Batch, LineKind, Roster, RuleHint, cast_batch, lines_from_segments, make_batches, rule_hints,
    unknown_speaker,
};

const RECENT_LINES: usize = 5;
const RECENT_CHARS: usize = 30;
/// 一次读一章的句子上限（章再长也一次读完）。
const MAX_SEGMENTS_PER_CHAPTER: u32 = u32::MAX;

struct ChapterInput {
    segments: Vec<aw_project::SegmentInfo>,
    lines: Vec<crate::Line>,
    batches: Vec<Batch>,
}

struct ChapterPlan {
    hints: Vec<Option<RuleHint>>,
    batches: Vec<Batch>,
}

pub(crate) struct Worker {
    project: Project,
    /// 发终态事件（暂停、待审核、取消）前先放锁：监听器收到事件就能立刻应用 / 放弃 / 续跑。
    lock: Mutex<Option<CastingLock>>,
    scope: CastingScope,
    engine: Arc<dyn LlmEngine>,
    listener: Arc<dyn CastingListener>,
    config: CastingConfig,
}

/// 一批之后循环怎么走。`Continue` 带上本批最近几句（进度事件用）。
enum Flow {
    Continue(Vec<RecentLine>),
    Stop,
}

impl Worker {
    pub fn new(
        project: Project,
        lock: CastingLock,
        scope: CastingScope,
        engine: Arc<dyn LlmEngine>,
        listener: Arc<dyn CastingListener>,
        config: CastingConfig,
    ) -> Self {
        Self {
            project,
            lock: Mutex::new(Some(lock)),
            scope,
            engine,
            listener,
            config,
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
        let lang = self.project.book()?.language;
        let chapters = self.chapter_ids()?;
        // 按章计算进度，避免将长书的正文、线索和历史窗口全部常驻内存。
        let mut sizes = Vec::new();
        for id in &chapters {
            if let Ok(cmd) = rx.try_recv() {
                self.command(Some(cmd))?;
                return Ok(());
            }
            sizes.push(self.batches(*id)?.batches.len());
        }
        let names: HashMap<_, _> = self
            .project
            .characters()?
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect();
        let job = self
            .project
            .casting_job()?
            .ok_or_else(|| ProjectError::Invalid("选角任务不见了".into()))?;
        let total: usize = sizes.iter().sum();
        let start_chapter = job
            .cursor_chapter
            .and_then(|c| chapters.iter().position(|id| *id == c))
            .unwrap_or(0);
        let mut done: usize = sizes[..start_chapter].iter().sum();
        let mut roster = self.initial_roster()?;
        for (ci, id) in chapters.into_iter().enumerate().skip(start_chapter) {
            if sizes[ci] == 0 {
                continue;
            }
            let plan = self.plan(id, lang, &names)?;
            let first = if ci == start_chapter {
                job.cursor_batch as usize
            } else {
                0
            };
            done += first.min(plan.batches.len());
            for batch in plan.batches.iter().skip(first) {
                let hints = &plan.hints[batch.start..batch.start + batch.lines.len()];
                let recent = match self.one_batch(rx, lang, batch, hints, &mut roster).await? {
                    Flow::Stop => return Ok(()),
                    Flow::Continue(r) => r,
                };
                done += 1;
                // save_casting_batch 已在同一事务内推进游标。
                self.listener.on_event(CastingEvent::Progress {
                    done_batches: count(done),
                    total_batches: count(total),
                    recent,
                });
            }
        }
        self.project
            .update_casting_job(CastingState::PendingReview, None, None)?;
        // 计数取自审核内容本身（从库里重建），与 casting_review 一致
        let review = super::review::review(&self.project)?;
        let new = review
            .characters
            .iter()
            .filter(|c| c.existing_id.is_none())
            .count();
        self.release_lock();
        self.listener.on_event(CastingEvent::ReadyForReview {
            new_characters: count(new),
            merge_suggestions: count(review.merge_suggestions.len()),
        });
        Ok(())
    }

    /// 跑一批；期间收到命令就丢弃在飞请求并按命令收尾。
    async fn one_batch(
        &self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        lang: Lang,
        batch: &Batch,
        hints: &[Option<RuleHint>],
        roster: &mut Roster,
    ) -> Result<Flow, ProjectError> {
        // 长书可能在统计进度或读取下一章时被编辑。失效后不能再发下一批正文。
        if !self
            .project
            .casting_job()?
            .is_some_and(|job| job.state == CastingState::Running)
        {
            return Err(ProjectError::Invalid(
                "正文或选角范围已变化，请放弃任务并重新选角".into(),
            ));
        }
        let result = tokio::select! {
            r = cast_batch(self.engine.as_ref(), lang, batch, hints, roster) => r,
            cmd = rx.recv() => return self.command(cmd),
        };
        let outcome = match result {
            Ok(o) => o,
            Err(e) => {
                self.pause_with(&e.to_string());
                return Ok(Flow::Stop);
            }
        };
        let lines = draft_lines(batch, hints, &outcome.lines);
        let chars = if outcome.found.is_empty() {
            Vec::new()
        } else {
            draft_characters(roster)
        };
        self.project
            .save_casting_batch(&lines, &chars, (batch.chapter_id, batch.no + 1))?;
        // 批与批之间也看一眼命令（命令到达时恰好一批刚完成）
        match rx.try_recv() {
            Ok(cmd) => self.command(Some(cmd)),
            Err(_) => Ok(Flow::Continue(recent(lang, batch, &outcome.lines))),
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

    fn chapter_ids(&self) -> Result<Vec<i64>, ProjectError> {
        let chapters = self.project.chapters()?;
        Ok(match &self.scope {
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
        })
    }

    fn batches(&self, id: i64) -> Result<ChapterInput, ProjectError> {
        let segs = self.project.segments(id, 0, MAX_SEGMENTS_PER_CHAPTER)?;
        let lines = lines_from_segments(&segs);
        let batches = make_batches(
            id,
            &lines,
            self.config.batch_dialogue,
            self.config.context_lines,
        );
        Ok(ChapterInput {
            segments: segs,
            lines,
            batches,
        })
    }

    fn plan(
        &self,
        id: i64,
        lang: Lang,
        names: &HashMap<i64, String>,
    ) -> Result<ChapterPlan, ProjectError> {
        let ChapterInput {
            segments: segs,
            lines,
            mut batches,
        } = self.batches(id)?;
        let locks: HashMap<_, _> = segs
            .iter()
            .filter(|s| s.speaker_locked)
            .map(|s| {
                (
                    s.id,
                    s.character_id
                        .and_then(|c| names.get(&c))
                        .map_or("?", String::as_str),
                )
            })
            .collect();
        let mut hints = rule_hints(&lines, lang);
        // 先分批再过滤，人工锁定不会挪动暂停游标。部分锁定的引号只写未锁句。
        for batch in &mut batches {
            for line in batch.context.iter_mut().chain(&mut batch.lines) {
                if line.kind != LineKind::Dialogue {
                    continue;
                }
                let mut confirmed: Vec<_> = line
                    .segment_ids
                    .iter()
                    .filter_map(|id| locks.get(id).copied())
                    .collect();
                if confirmed.is_empty() {
                    continue;
                }
                confirmed.dedup();
                let label = if lang == Lang::En {
                    "User-confirmed"
                } else {
                    "人工确认"
                };
                line.text = format!("[{label} {}] {}", confirmed.join(" / "), line.text);
                line.segment_ids.retain(|id| !locks.contains_key(id));
                if line.segment_ids.is_empty() {
                    line.kind = LineKind::Narration;
                }
            }
            for (index, line) in batch.lines.iter().enumerate() {
                if line.kind != LineKind::Dialogue {
                    hints[batch.start + index] = None;
                }
            }
        }
        Ok(ChapterPlan { hints, batches })
    }

    fn initial_roster(&self) -> Result<Roster, ProjectError> {
        super::review::project_roster(&self.project)
    }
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
