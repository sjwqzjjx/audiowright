// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 处理一句的结果：写缓存、改状态、重试、章完成、进度节流。

use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use aw_project::{JobState, ProjectError, ReadyInfo};
use aw_text::sys_error::{io_message, storage_fault};

use crate::engine::SynthError;
use crate::events::RenderEvent;
use crate::scheduler::{Job, Outcome, RequestId, Scheduler};

/// 失败自动重试 2 次：第 3 次失败才标 Failed。
const MAX_ATTEMPTS: u32 = 3;
/// 进度事件的最小间隔。
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

impl Scheduler {
    /// 同键只写一份音频、记一笔费用；取消后重新提交的同键任务不接收旧结果。
    pub fn complete(&mut self, request: RequestId, outcome: Outcome) -> Result<(), ProjectError> {
        let Entry::Occupied(entry) = self.in_flight.entry(request.key) else {
            return Ok(());
        };
        if entry.get().ticket != request.ticket {
            return Ok(());
        }
        let (key, flight) = entry.remove_entry();
        self.starved = false;
        let now = Instant::now();
        self.stall
            .completed(now.duration_since(flight.started), now);
        self.release(flight.cost);

        let charged = matches!(outcome, Ok(Ok(_)));
        let result = self.apply(key, flight.profile, &flight.jobs, outcome);
        // 即使某个句子已被编辑或写库失败，云端成功的请求仍要记账。
        if charged {
            self.charge(flight.cost);
        }
        result
    }

    fn apply(
        &mut self,
        key: String,
        profile: String,
        jobs: &[Job],
        outcome: Outcome,
    ) -> Result<(), ProjectError> {
        let error = match outcome {
            Err(_) => return self.reset_jobs(jobs),
            Ok(Ok(audio)) => {
                let written = self.cache.write(&key, audio.sample_rate, &audio.pcm_f32le);
                drop(audio.pcm_f32le);
                match written {
                    Ok(ms) => {
                        let info = ReadyInfo {
                            render_key: Some(key),
                            model_id: Some(audio.model_id),
                            model_profile: Some(profile),
                            duration_ms: ms,
                        };
                        // 某句写回失败仍处理其余句子，最后向调度循环报告首个错误。
                        let mut result = Ok(());
                        for job in jobs {
                            self.attempts.remove(&job.id);
                            result = result.and(self.ready(
                                job.id,
                                job.chapter_id,
                                job.rev,
                                &info,
                                false,
                            ));
                        }
                        return result;
                    }
                    Err(e) => {
                        if let Some(fault) = storage_fault(&e) {
                            let result = self.reset_jobs(jobs);
                            self.storage_down(&ProjectError::from(fault));
                            return result;
                        }
                        format!("写缓存失败：{}", io_message(&e))
                    }
                }
            }
            Ok(Err(SynthError::Unavailable(message))) => {
                let result = self.reset_jobs(jobs);
                if !self.engine_down {
                    self.engine_down = true;
                    self.emit(RenderEvent::EngineUnavailable { message });
                }
                return result;
            }
            Ok(Err(e @ (SynthError::Failed(_) | SynthError::Cancelled))) => e.to_string(),
        };
        let mut result = Ok(());
        for job in jobs.iter().rev() {
            result = result.and(self.failure(job, &error));
        }
        result
    }

    /// 逆序放回队首，保持同一批试听句的先后次序。
    fn reset_jobs(&mut self, jobs: &[Job]) -> Result<(), ProjectError> {
        let mut result = Ok(());
        for job in jobs.iter().rev() {
            result = result.and(self.reset_job(job).map(drop));
        }
        result
    }

    fn reset_job(&mut self, job: &Job) -> Result<bool, ProjectError> {
        if !self.project.mark_pending(job.id, job.rev)? {
            self.attempts.remove(&job.id);
            return Ok(false);
        }
        self.restore_source(job);
        Ok(true)
    }

    /// 计一次失败；不到上限改回待合成（马上会被重新选中），到上限标 Failed。
    fn failure(&mut self, job: &Job, message: &str) -> Result<(), ProjectError> {
        let n = match self.attempts.get(&job.id) {
            Some(&(rev, count)) if rev == job.rev => count + 1,
            _ => 1,
        };
        if n >= MAX_ATTEMPTS {
            self.attempts.remove(&job.id);
            return self.give_up(job.id, job.chapter_id, job.rev, message);
        }
        if !self.reset_job(job)? {
            return Ok(());
        }
        self.attempts.insert(job.id, (job.rev, n));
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
