// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 处理渲染器发来的命令：排队、提示、取消、暂停、换一版、清理缓存、停止。

use aw_project::{CloudOutcome, JobState, ProjectError};

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::cache::GcStats;
use crate::key::EngineKind;
use crate::renderer::{Command, RenderError, Target};
use crate::scheduler::{Hint, Scheduler};

/// 内部重启的收尾：等已发出的云端请求做完，到点还没回来的放弃。
pub(crate) struct Settling {
    pub deadline: Instant,
    reply: futures::channel::oneshot::Sender<u32>,
}

impl Scheduler {
    pub fn handle(&mut self, cmd: Command) {
        // 命令可能带来新的活（排队、换一版、提示、继续）：下一轮重新扫描
        if !matches!(cmd, Command::CloudMetrics(_)) {
            self.starved = false;
        }
        // 别的窗口在渲染器运行中做了撤销：用户再操作这个项目时就复核恢复出的就绪
        if matches!(
            cmd,
            Command::Enqueue(..)
                | Command::Focus(_)
                | Command::Edited(_)
                | Command::Hint(_)
                | Command::Preview(_)
        ) && let Err(e) = self.recheck_restored()
        {
            self.halt(&e);
        }
        match cmd {
            Command::Enqueue(target, reply) => {
                let r = self.enqueue(target).map_err(RenderError::from);
                self.idle_sent = false;
                let _ = reply.send(r);
            }
            Command::Hint(seg) => {
                // 句子不存在时清掉提示
                self.hint = self
                    .project
                    .find_candidate(seg)
                    .ok()
                    .flatten()
                    .map(|c| Hint {
                        segment_id: seg,
                        chapter_id: c.chapter_id,
                        idx: c.idx,
                    });
            }
            Command::Focus(ch) => self.focus = ch,
            Command::Edited(ch) => {
                if let Err(e) = self.requeue_edited(ch) {
                    self.halt(&e);
                }
            }
            Command::CancelChapter(ch) => {
                if let Err(e) = self.cancel_chapter(ch) {
                    self.halt(&e);
                }
            }
            Command::CancelAll => {
                if let Err(e) = self.cancel_all() {
                    self.halt(&e);
                }
            }
            Command::Pause => self.paused = true,
            Command::HoldCloud(ids) => {
                self.held_cloud = ids.into_iter().collect();
                self.idle_sent = false;
            }
            Command::PauseCloud => self.engines.throttle.pause(),
            // 收尾中不再恢复取句
            Command::Resume | Command::ResumeLocal if self.settling.is_some() => {}
            Command::Resume => {
                self.resume_local();
                if self.engines.throttle.halted() {
                    self.cloud.retries.clear();
                    self.engines.throttle.resume(Instant::now());
                }
            }
            Command::ResumeLocal => self.resume_local(),
            Command::Regenerate(seg, reply) => {
                let r = self.regenerate(seg).map_err(RenderError::from);
                let _ = reply.send(r);
            }
            Command::Preview(ids) => {
                for id in ids {
                    if !self.preview.contains(&id) {
                        self.preview.push_back(id);
                    }
                }
                self.idle_sent = false;
            }
            Command::CloudMetrics(reply) => {
                let _ = reply.send(self.cloud_metrics().map_err(RenderError::from));
            }
            Command::Gc(reply) => {
                let _ = reply.send(self.gc());
            }
            // run 循环自己处理 Shutdown 和 Settle
            Command::Shutdown(_) | Command::Settle(..) => {}
        }
    }

    /// 清掉暂停和引擎不可用，云端暂停不动。
    fn resume_local(&mut self) {
        self.paused = false;
        self.engine_down = false;
        self.idle_sent = false;
        self.reload_spend();
    }

    /// 已经发出 HTTP 的云端请求数（还没发出的取消不花钱）。
    fn sent_cloud_requests(&self) -> u32 {
        self.in_flight
            .values()
            .filter(|f| {
                f.dispatch
                    .as_ref()
                    .is_some_and(|(_, gate)| gate.load(Ordering::Acquire))
            })
            .count() as u32
    }

    /// 开始收尾：不再取句，本机在飞的直接取消（不花钱），云端在飞的等它做完。
    pub(crate) fn begin_settle(
        &mut self,
        timeout: Duration,
        reply: futures::channel::oneshot::Sender<u32>,
    ) {
        self.paused = true;
        let local: HashSet<i64> = self
            .in_flight
            .values()
            .filter(|f| f.engine == EngineKind::Local)
            .flat_map(|f| f.jobs.iter().map(|j| j.id))
            .collect();
        if !local.is_empty() {
            // 写库失败也继续收尾；遗留的“合成中”下次启动时复位
            let _ = self.abort_where(|id, _| local.contains(&id));
        }
        // 已有收尾在等时沿用较早的期限，旧的等待方拿不到放弃数（按 0 处理）
        let deadline = self
            .settling
            .take()
            .map_or(Instant::now() + timeout, |s| s.deadline);
        self.settling = Some(Settling { deadline, reply });
    }

    /// 收尾结束（云端都回来了或到点）时停止并回复放弃数，返回 true 让循环退出。
    pub(crate) fn finish_settle(&mut self, now: Instant) -> bool {
        let Some(settling) = &self.settling else {
            return false;
        };
        let waiting = self
            .in_flight
            .values()
            .any(|f| f.engine == EngineKind::Volc);
        if waiting && now < settling.deadline {
            return false;
        }
        let abandoned = self.sent_cloud_requests();
        let Some(settling) = self.settling.take() else {
            return false;
        };
        self.stop(None);
        let _ = settling.reply.send(abandoned);
        true
    }

    fn enqueue(&mut self, target: Target) -> Result<u32, ProjectError> {
        let chapters = match target {
            Target::Chapter(id) => vec![id],
            Target::Volume(id) => self.project.volume_chapter_ids(id)?,
            Target::Book => self.project.book_chapter_ids()?,
        };
        let added = self.project.enqueue_chapters(&chapters, 0)?;
        // 排队会把失败句改回待合成、加入新章：整体重算一次进度
        self.progress.reload(&self.project.progress_by_chapter()?);
        self.progress_changed();
        Ok(added)
    }

    fn requeue_edited(&mut self, ch: i64) -> Result<(), ProjectError> {
        if self.project.requeue_finished(ch)? {
            self.progress.reload(&self.project.progress_by_chapter()?);
            self.progress_changed();
            self.idle_sent = false;
        }
        Ok(())
    }

    /// 只移除符合条件的句子。最后一句离开时才取消合成并释放费用预留。
    /// 所有调用方都是用户主动的操作（取消句子 / 章节 / 全部、换一版、停止渲染、关闭项目）。
    fn abort_where(&mut self, pred: impl Fn(i64, i64) -> bool) -> Result<(), ProjectError> {
        let mut cancelled = Vec::new();
        let mut released = 0u64;
        let mut settlements = Vec::new();
        self.in_flight.retain(|key, flight| {
            cancelled.extend(
                flight
                    .jobs
                    .extract_if(.., |job| pred(job.id, job.chapter_id)),
            );
            if flight.jobs.is_empty() {
                if let Some((id, gate)) = flight.dispatch.take() {
                    self.cloud
                        .complete(key, flight.started, std::time::Instant::now(), false);
                    // 这里都是用户主动的取消（取消、换一版、停止、关闭项目）：已发出的请求直接放弃，
                    // 不要求核账；按已发出计入花费。超时、断线等非主动的不明结果仍走核账。
                    let outcome = if gate.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        CloudOutcome::Abandoned
                    } else {
                        CloudOutcome::Rejected
                    };
                    settlements.push((id, outcome));
                }
                flight.abort.abort();
                released = released.saturating_add(flight.cost);
                return false;
            }
            true
        });
        self.release(released);
        for (id, outcome) in settlements {
            self.settle(id, outcome);
        }
        let mut result = Ok(());
        for job in cancelled {
            self.attempts.remove(&job.id);
            result = result.and(self.project.mark_pending(job.id, job.rev).map(drop));
        }
        result
    }

    fn cancel_chapter(&mut self, ch: i64) -> Result<(), ProjectError> {
        self.project.set_job_state(ch, JobState::Cancelled)?;
        self.progress.job_cancelled(ch);
        self.progress_changed();
        if self.focus == Some(ch) {
            self.focus = None;
        }
        if self.hint.is_some_and(|h| h.chapter_id == ch) {
            self.hint = None;
        }
        self.regen.retain(|&(_, c)| c != ch);
        self.abort_where(|_, c| c == ch)?;
        // 暂停时试听句可能已回到队首，继续渲染不能让已取消的章重新启动。
        let mut i = 0;
        while let Some(&id) = self.preview.get(i) {
            if self
                .project
                .find_candidate(id)?
                .is_some_and(|c| c.chapter_id != ch)
            {
                i += 1;
            } else {
                self.preview.remove(i);
                self.attempts.remove(&id);
            }
        }
        Ok(())
    }

    fn cancel_all(&mut self) -> Result<(), ProjectError> {
        self.project.cancel_all_jobs()?;
        self.progress.all_cancelled();
        self.progress_changed();
        self.focus = None;
        self.hint = None;
        self.regen.clear();
        self.preview.clear();
        self.cloud.retries.clear();
        self.attempts.clear();
        self.abort_where(|_, _| true)
    }

    fn regenerate(&mut self, seg: i64) -> Result<(), ProjectError> {
        let c = self.project.candidate(seg)?;
        self.abort_where(|id, _| id == seg)?;
        self.attempts.remove(&seg);
        self.project.bump_nonce(seg)?;
        let status = self.project.chapter_render_status(c.chapter_id)?;
        self.progress.update(c.chapter_id, &status);
        self.progress_changed();
        self.regen.push_front((seg, c.chapter_id));
        self.idle_sent = false;
        Ok(())
    }

    /// 导出正在固定素材（持有清理锁）时跳过本轮清理，不在调度任务里阻塞等待。
    fn gc(&self) -> Result<GcStats, RenderError> {
        let Some(_guard) = self.project.try_lock_cache_cleanup()? else {
            return Ok(GcStats {
                skipped: true,
                ..GcStats::default()
            });
        };
        let keys = self.project.referenced_render_keys()?;
        self.cache
            .gc(&keys)
            .map_err(|e| RenderError::Io(aw_text::sys_error::io_message(&e)))
    }

    /// 停止：中止全部在飞请求并改回待合成，丢弃请求 future（引擎随之取消）、释放项目锁，
    /// 然后回复等待方——`shutdown` 返回后可以立即重新启动渲染器。
    pub fn stop(&mut self, reply: Option<futures::channel::oneshot::Sender<()>>) {
        // 停止时写库失败也要继续退出；遗留的 Rendering 下次渲染器启动时复位
        let _ = self.abort_where(|_, _| true);
        self.futures.clear();
        self.lock = None;
        if let Some(r) = reply {
            let _ = r.send(());
        }
    }
}
