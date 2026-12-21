// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 处理一句的结果：写缓存、改状态、重试、章完成、进度节流。

use std::time::{Duration, Instant};

use aw_project::{JobState, ProjectError, ReadyInfo};
use aw_text::sys_error::{io_message, storage_fault};

use crate::engine::SynthError;
use crate::events::RenderEvent;
use crate::scheduler::{Job, Outcome, Scheduler};

/// 失败自动重试 2 次：第 3 次失败才标 Failed。
const MAX_ATTEMPTS: u32 = 3;
/// 进度事件的最小间隔。
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

impl Scheduler {
    /// 引擎返回（或被中止）的一句。已被取消、换一版替代的旧请求直接丢弃。
    pub fn complete(&mut self, job: Job, outcome: Outcome) -> Result<(), ProjectError> {
        let current = self
            .in_flight
            .get(&job.id)
            .is_some_and(|f| f.ticket == job.ticket);
        if !current {
            return Ok(());
        }
        self.starved = false;
        if let Some(f) = self.in_flight.remove(&job.id) {
            let now = Instant::now();
            self.stall.completed(now.duration_since(f.started), now);
        }
        self.release(job.cost);
        let charged = matches!(outcome, Ok(Ok(_))).then_some(job.cost);
        let result = self.apply(job, outcome);
        // 先写缓存、改状态，再记账：记账失败不会让句子卡在“合成中”、音频也不会丢
        if let Some(cost) = charged {
            self.charge(cost);
        }
        result
    }

    fn apply(&mut self, job: Job, outcome: Outcome) -> Result<(), ProjectError> {
        match outcome {
            // 中止的请求在取消时已经处理过；走到这里说明是丢失的竞态，按待合成处理
            Err(_aborted) => self.project.mark_pending(job.id, job.rev).map(drop),
            Ok(Ok(audio)) => {
                let written = self
                    .cache
                    .write(&job.key, audio.sample_rate, &audio.pcm_f32le);
                let model_id = audio.model_id;
                // 音频写完立即释放，不留在内存里
                drop(audio.pcm_f32le);
                match written {
                    Ok(ms) => {
                        self.attempts.remove(&job.id);
                        let info = ReadyInfo {
                            render_key: Some(job.key),
                            model_id: Some(model_id),
                            model_profile: Some(job.profile.clone()),
                            duration_ms: ms,
                        };
                        self.ready(job.id, job.chapter_id, job.rev, &info, false)
                    }
                    Err(e) => match storage_fault(&e) {
                        // 磁盘满、外置盘断开：不是这一句的问题，不计次，整体暂停
                        Some(fault) => {
                            self.project.mark_pending(job.id, job.rev)?;
                            self.storage_down(&ProjectError::from(fault));
                            Ok(())
                        }
                        None => self.failure(&job, &format!("写缓存失败：{}", io_message(&e))),
                    },
                }
            }
            Ok(Err(SynthError::Unavailable(message))) => {
                self.project.mark_pending(job.id, job.rev)?;
                if !self.engine_down {
                    self.engine_down = true;
                    self.emit(RenderEvent::EngineUnavailable { message });
                }
                Ok(())
            }
            Ok(Err(e @ (SynthError::Failed(_) | SynthError::Cancelled))) => {
                self.failure(&job, &e.to_string())
            }
        }
    }

    /// 计一次失败；不到上限改回待合成（马上会被重新选中），到上限标 Failed。
    fn failure(&mut self, job: &Job, message: &str) -> Result<(), ProjectError> {
        let n = self.attempts.get(&job.id).copied().unwrap_or(0) + 1;
        if n >= MAX_ATTEMPTS {
            self.attempts.remove(&job.id);
            return self.give_up(job.id, job.chapter_id, job.rev, message);
        }
        if !self.project.mark_pending(job.id, job.rev)? {
            // 句子已被改过或删掉：这次失败作废，不计次
            self.attempts.remove(&job.id);
            return Ok(());
        }
        self.attempts.insert(job.id, n);
        self.emit(RenderEvent::SegmentFailed {
            segment_id: job.id,
            chapter_id: job.chapter_id,
            message: message.to_string(),
            will_retry: true,
        });
        Ok(())
    }

    /// 标 Failed 并保存原因，不再重试。句子已被改过或删掉时什么都不做。
    pub fn give_up(
        &mut self,
        id: i64,
        chapter_id: i64,
        rev: i64,
        message: &str,
    ) -> Result<(), ProjectError> {
        if !self.project.mark_failed(id, rev, message)? {
            return Ok(());
        }
        let status = self.project.chapter_render_status(chapter_id)?;
        self.progress.update(chapter_id, &status);
        self.emit(RenderEvent::SegmentFailed {
            segment_id: id,
            chapter_id,
            message: message.to_string(),
            will_retry: false,
        });
        self.progress_changed();
        Ok(())
    }

    /// 写回就绪状态、发事件；章内全部就绪时发 ChapterReady 并把任务置 Done。
    /// 句子在合成期间被改过（rev 变了）或删掉时丢弃结果：缓存文件按内容寻址，留着无害；
    /// 改过的句子保持 Stale，稍后按新内容重新合成。
    pub fn ready(
        &mut self,
        id: i64,
        chapter_id: i64,
        rev: i64,
        info: &ReadyInfo,
        cached: bool,
    ) -> Result<(), ProjectError> {
        if !self.project.mark_ready(id, rev, info)? {
            return Ok(());
        }
        self.emit(RenderEvent::SegmentReady {
            segment_id: id,
            chapter_id,
            duration_ms: info.duration_ms,
            cached,
        });
        let status = self.project.chapter_render_status(chapter_id)?;
        self.progress.update(chapter_id, &status);
        if status.ready == status.total {
            self.project.set_job_state(chapter_id, JobState::Done)?;
            self.progress.job_done(chapter_id);
            self.emit(RenderEvent::ChapterReady { chapter_id });
        }
        self.progress_changed();
        Ok(())
    }

    /// 排队的章已经没有可合成的句子（全部就绪，或剩下的失败了）：任务置 Done。
    pub fn finish_job(&mut self, chapter_id: i64) -> Result<(), ProjectError> {
        let status = self.project.chapter_render_status(chapter_id)?;
        self.project.set_job_state(chapter_id, JobState::Done)?;
        self.progress.update(chapter_id, &status);
        self.progress.job_done(chapter_id);
        if status.ready == status.total {
            self.emit(RenderEvent::ChapterReady { chapter_id });
        }
        self.progress_changed();
        Ok(())
    }

    pub fn progress_changed(&mut self) {
        self.progress_dirty = true;
        let due = self
            .last_progress
            .is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL);
        if due {
            self.flush_progress();
        }
    }

    /// 有未发的进度时，下一次可以发的时刻。
    pub fn progress_deadline(&self) -> Option<Instant> {
        if !self.progress_dirty {
            return None;
        }
        Some(
            self.last_progress
                .map_or_else(Instant::now, |t| t + PROGRESS_INTERVAL),
        )
    }

    /// 发进度事件。计数在内存里（见 `ProgressTracker`），不查库。
    pub fn flush_progress(&mut self) {
        let (queued, ready, failed) = self.progress.totals();
        self.progress_dirty = false;
        self.last_progress = Some(Instant::now());
        self.emit(RenderEvent::Progress {
            queued_segments: queued,
            ready_segments: ready,
            failed_segments: failed,
        });
    }
}
