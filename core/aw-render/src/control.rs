// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 处理渲染器发来的命令：排队、提示、取消、暂停、换一版、清理缓存、停止。

use aw_project::{JobState, ProjectError};

use crate::cache::GcStats;
use crate::renderer::{Command, RenderError, Target};
use crate::scheduler::{Hint, Scheduler};

impl Scheduler {
    pub fn handle(&mut self, cmd: Command) {
        // 命令可能带来新的活（排队、换一版、提示、继续）：下一轮重新扫描
        self.starved = false;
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
            Command::Resume => {
                self.paused = false;
                self.engine_down = false;
                self.idle_sent = false;
                self.reload_spend();
            }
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
            Command::Gc(reply) => {
                let _ = reply.send(self.gc());
            }
            // run 循环自己处理 Shutdown
            Command::Shutdown(_) => {}
        }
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

    /// 只移除符合条件的句子。最后一句离开时才取消合成并释放费用预留。
    fn abort_where(&mut self, pred: impl Fn(i64, i64) -> bool) -> Result<(), ProjectError> {
        let mut cancelled = Vec::new();
        let mut released = 0u64;
        self.in_flight.retain(|_, flight| {
            cancelled.extend(
                flight
                    .jobs
                    .extract_if(.., |job| pred(job.id, job.chapter_id)),
            );
            if flight.jobs.is_empty() {
                flight.abort.abort();
                released = released.saturating_add(flight.cost);
                return false;
            }
            true
        });
        self.release(released);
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

    fn gc(&self) -> Result<GcStats, RenderError> {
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
