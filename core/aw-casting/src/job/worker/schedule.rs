// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 几章同时判。同一线程上交替推进，只有等模型应答的时间是并行的；章内仍按批串行。
//! 每章只依赖档案和本章正文，所以同时判几章都不影响结果。
//! 命令、限流、正文改动都在这里收口：先让在判的章停下，再统一处理，终态事件只发一次。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use aw_project::{CastingState, ChapterInfo, ProjectError};
use aw_text::Lang;
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use tokio::sync::{mpsc, watch};

use super::{Worker, count};
use crate::dossier::cast::Cast;
use crate::job::cache::BatchMetrics;
use crate::job::{CastingEvent, CastingScope, Command};

/// 一遍（或一章）跑下来的结果。
pub(super) enum Pass {
    Done,
    /// 有章在请求途中被改：重读任务与正文再跑。
    Restart,
    /// 这一章先让出，稍后从存下的批接着判。
    Yield,
    /// 出错，要暂停。
    Failed(String),
    /// 已暂停、取消或停止。
    Stopped,
}

/// 一遍里各章共用的状态。都在同一线程上，借用不跨等待点。
pub(super) struct Run<'a> {
    pub scope_json: &'a str,
    pub lang: Lang,
    pub names: HashMap<i64, String>,
    pub namespace: String,
    /// 每章（已判批数，总批数）。没读到的章先用估计值。
    progress: RefCell<BTreeMap<i64, (usize, usize)>>,
    /// 正在判的章在书中的次序。
    active: RefCell<BTreeSet<usize>>,
    /// 判完手上这一批就收住。
    ease: Cell<bool>,
    /// 立即停下，丢弃在飞的请求。
    stop: watch::Sender<bool>,
}

impl Run<'_> {
    pub fn note(&self, chapter: i64, done: usize, total: usize) {
        self.progress
            .borrow_mut()
            .insert(chapter, (done.min(total), total));
    }

    /// 全书（已判批数，总批数）。
    pub fn totals(&self) -> (usize, usize) {
        let progress = self.progress.borrow();
        progress
            .values()
            .fold((0, 0), |(d, t), (done, total)| (d + done, t + total))
    }

    pub fn stopped(&self) -> bool {
        *self.stop.borrow()
    }

    /// 等到要求停下为止。
    pub async fn until_stopped(&self) {
        // 发送端就在 self 里，不会先关闭
        let _ = self.stop.subscribe().wait_for(|stop| *stop).await;
    }

    /// 同时判的章数降下来后，书里靠后的章在批与批之间让出。
    pub fn must_yield(&self, order: usize, limit: usize) -> bool {
        self.ease.get() || self.active.borrow().range(..order).count() >= limit
    }
}

impl Worker {
    /// 先认识全书人物，再按书中顺序判各章。判完的章直接跳过，只在轮到时读正文。
    pub(super) async fn pass(
        &self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<Pass, ProjectError> {
        let lang = self.project.book()?.language;
        let chapters = self.chapter_ids(&self.project.chapters()?);
        let job = self
            .project
            .casting_job()?
            .ok_or_else(|| ProjectError::Invalid("选角任务不见了".into()))?;
        if job.state != CastingState::Running
            || crate::job::saved_scope(&job).as_ref() != Some(&self.plan.scope)
        {
            return Err(ProjectError::Invalid("选角任务已失效或范围已变更".into()));
        }
        let counts = self.project.casting_dialogue_counts()?;
        let estimate = |id: &i64| {
            (counts.get(id).copied().unwrap_or_default() as usize)
                .div_ceil(self.plan.config.batch_dialogue.max(1))
        };
        if let Some(stop) = self.know_people(rx, lang, &chapters, &estimate).await? {
            return Ok(stop);
        }
        let run = Run {
            scope_json: &job.scope_json,
            lang,
            names: self.plan.names(&self.project)?,
            namespace: self.plan.namespace(lang),
            progress: Default::default(),
            active: Default::default(),
            ease: Cell::new(false),
            stop: watch::Sender::new(false),
        };
        for id in &chapters {
            let saved = self.project.casting_chapter_plan_len(*id)? as usize;
            run.note(*id, saved, estimate(id).max(saved));
        }
        match self.judge(rx, &run, &chapters).await? {
            Pass::Done => self.finish(&job.scope_json, &chapters),
            Pass::Failed(reason) => {
                self.pause_with(&reason);
                Ok(Pass::Stopped)
            }
            other => Ok(other),
        }
    }

    async fn judge(
        &self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        run: &Run<'_>,
        chapters: &[i64],
    ) -> Result<Pass, ProjectError> {
        let mut waiting: BTreeSet<usize> = (0..chapters.len()).collect();
        let mut running = FuturesUnordered::new();
        let mut version = self.project.data_version()?;
        let mut cast = Rc::new(Cast::load(&self.project)?);
        let mut end = Pass::Done;
        loop {
            while matches!(end, Pass::Done) && running.len() < self.limit.get() {
                let Some(order) = waiting.pop_first() else {
                    break;
                };
                let id = chapters[order];
                if self.project.casting_chapter_finished(id)? {
                    self.skip(run, id)?;
                    continue;
                }
                // 用户可能刚改过档案，没判的章用新的
                let now = self.project.data_version()?;
                if std::mem::replace(&mut version, now) != now {
                    cast = Rc::new(Cast::load(&self.project)?);
                }
                run.active.borrow_mut().insert(order);
                let cast = Rc::clone(&cast);
                running.push(async move { (order, self.chapter(run, &cast, order, id).await) });
            }
            let next = tokio::select! {
                biased;
                cmd = rx.recv() => Err(cmd),
                next = running.next() => Ok(next),
            };
            let (order, result) = match next {
                Err(cmd) => {
                    run.stop.send_replace(true);
                    // 让在飞的批停下并记下花费
                    while running.next().await.is_some() {}
                    self.command(cmd)?;
                    return Ok(Pass::Stopped);
                }
                Ok(None) => return Ok(end),
                Ok(Some(one)) => one,
            };
            run.active.borrow_mut().remove(&order);
            match result {
                Ok(Pass::Done | Pass::Stopped) => {}
                Ok(Pass::Yield) => {
                    waiting.insert(order);
                }
                Ok(Pass::Restart) => {
                    run.ease.set(true);
                    if matches!(end, Pass::Done) {
                        end = Pass::Restart;
                    }
                }
                Ok(Pass::Failed(reason)) => {
                    run.stop.send_replace(true);
                    if !matches!(end, Pass::Failed(_)) {
                        end = Pass::Failed(reason);
                    }
                }
                Err(e) => {
                    run.stop.send_replace(true);
                    while running.next().await.is_some() {}
                    return Err(e);
                }
            }
        }
    }

    /// 判完的章只计进度。
    fn skip(&self, run: &Run<'_>, id: i64) -> Result<(), ProjectError> {
        let n = self.project.casting_chapter_plan_len(id)?;
        for batch_no in 0..n {
            self.record(BatchMetrics {
                chapter_id: id,
                batch_no,
                completed: true,
                restored: true,
                ..Default::default()
            });
        }
        run.note(id, n as usize, n as usize);
        Ok(())
    }

    fn finish(&self, scope_json: &str, chapters: &[i64]) -> Result<Pass, ProjectError> {
        // 先统计审核内容，避免在状态切换与发布事件之间再扫描整书草稿。
        let start = Instant::now();
        let review = crate::job::review::review(&self.project)?;
        self.review_ms
            .fetch_add(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        let new = review
            .characters
            .iter()
            .filter(|c| c.existing_id.is_none())
            .count();
        // 旧列表看不到本轮新打开的章。范围变化或又有补跑时，放弃本轮统计。
        let book = matches!(self.plan.scope, CastingScope::Book);
        if !self
            .project
            .finish_casting_if_current(scope_json, chapters, book)?
        {
            return Ok(Pass::Restart);
        }
        self.release_lock();
        self.listener.on_event(CastingEvent::ReadyForReview {
            new_characters: count(new),
            merge_suggestions: count(review.merge_suggestions.len()),
        });
        Ok(Pass::Done)
    }

    pub(super) fn command(&self, cmd: Option<Command>) -> Result<(), ProjectError> {
        match cmd {
            Some(Command::Cancel) => {
                self.project.discard_casting()?;
                // 任务期间改的名字这时写进工程
                crate::dossier::sync::sync(&self.project, aw_project::PersonSource::Project)?;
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
        Ok(())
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
