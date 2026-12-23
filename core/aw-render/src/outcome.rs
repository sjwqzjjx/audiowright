// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 处理一句的结果：写缓存、改状态、重试、章完成、进度节流。

use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use aw_project::{CloudOutcome, JobState, ProjectError, ReadyInfo, RenderManifest};
use aw_text::sys_error::{io_message, storage_fault};

use crate::engine::SynthError;
use crate::events::{CloudPauseReason, RenderEvent};
use crate::key::{EngineKind, artifact_key};
use crate::scheduler::{Job, Outcome, RequestId, Scheduler};
use crate::throttle::Verdict;

/// 失败自动重试 2 次：第 3 次失败才标 Failed。
const MAX_ATTEMPTS: u32 = 3;
/// 超时只试 1 次：推理服务已在新进程里重试过一次，这里再重试会让卡死的句子最多合成 6 次。
const MAX_TIMEOUT_ATTEMPTS: u32 = 1;
/// 进度事件的最小间隔。
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// 一次请求发给了哪个引擎、什么时候发出的（限流时区分“退避开始前就发出的迟到请求”）。
#[derive(Clone, Copy)]
struct Sent {
    engine: EngineKind,
    at: Instant,
}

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

        let mut charge_id = None;
        if let Some((id, _)) = flight.dispatch {
            let retry = matches!(
                outcome,
                Ok(Err(
                    SynthError::RateLimited { .. } | SynthError::ServiceBusy { .. }
                ))
            );
            self.cloud.complete(&key, flight.started, now, retry);
            match &outcome {
                Ok(Ok(_)) => {
                    self.engines.throttle.on_success();
                    charge_id = Some(id);
                }
                Ok(Err(SynthError::BillingUnknown(_))) => self.settle(id, CloudOutcome::Unknown),
                _ => self.settle(id, CloudOutcome::Rejected),
            }
        }
        let sent = Sent {
            engine: flight.engine,
            at: flight.started,
        };
        self.apply(key, flight.manifest, sent, &flight.jobs, outcome, charge_id)
    }

    fn apply(
        &mut self,
        key: String,
        mut manifest: RenderManifest,
        sent: Sent,
        jobs: &[Job],
        outcome: Outcome,
        charge_id: Option<String>,
    ) -> Result<(), ProjectError> {
        let (error, max_attempts) = match outcome {
            Err(_) => return self.reset_jobs(jobs),
            Ok(Ok(audio)) => {
                manifest.model_id = audio.model_id;
                manifest.render_key =
                    artifact_key(key, &manifest.model_profile, &manifest.model_id);
                let written =
                    self.cache
                        .write(&manifest.render_key, audio.sample_rate, &audio.pcm_f32le);
                drop(audio.pcm_f32le);
                // 成功就计费。缓存写入失败时，在同一事务里保留已扣款的同键保护。
                if let Some(id) = charge_id {
                    self.settle(
                        id,
                        if written.is_ok() {
                            CloudOutcome::Saved
                        } else {
                            CloudOutcome::CacheFailed
                        },
                    );
                }
                match written {
                    Ok(ms) => {
                        if let Err(error) = self.project.save_render_manifest(&manifest) {
                            self.reset_jobs(jobs)?;
                            return Err(error);
                        }
                        self.fallbacks.note(&manifest);
                        let info = ReadyInfo {
                            render_key: Some(manifest.render_key),
                            model_id: Some(manifest.model_id),
                            model_profile: Some(manifest.model_profile),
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
                        (format!("写缓存失败：{}", io_message(&e)), MAX_ATTEMPTS)
                    }
                }
            }
            Ok(Err(SynthError::Unavailable(message))) => {
                let result = self.reset_jobs(jobs);
                self.engine_unavailable(sent.engine, message);
                return result;
            }
            Ok(Err(SynthError::RateLimited {
                message,
                retry_after,
            })) => {
                let result = self.reset_jobs(jobs);
                self.backoff(
                    &key,
                    sent,
                    message,
                    retry_after,
                    CloudPauseReason::RateLimited,
                );
                return result;
            }
            Ok(Err(SynthError::ServiceBusy {
                message,
                retry_after,
            })) => {
                let result = self.reset_jobs(jobs);
                self.backoff(
                    &key,
                    sent,
                    message,
                    retry_after,
                    CloudPauseReason::Unavailable,
                );
                return result;
            }
            Ok(Err(SynthError::BillingUnknown(message))) => {
                self.engine_unavailable(sent.engine, message.clone());
                (message, 1)
            }
            Ok(Err(e @ SynthError::TimedOut(_))) => (e.to_string(), MAX_TIMEOUT_ATTEMPTS),
            Ok(Err(e @ (SynthError::Failed(_) | SynthError::Cancelled))) => {
                (e.to_string(), MAX_ATTEMPTS)
            }
        };
        // 永久拒绝、提交后错误、已成功收费但写缓存失败，都不能触发二次付费。
        let max_attempts = if sent.engine == EngineKind::Volc {
            1
        } else {
            max_attempts
        };
        let mut result = Ok(());
        for job in jobs.iter().rev() {
            result = result.and(self.failure(job, &error, max_attempts));
        }
        result
    }

    /// 本机引擎不可用：暂停整个循环。云端不可用：只暂停云端句子，本机继续。都只通知一次。
    pub(crate) fn engine_unavailable(&mut self, engine: EngineKind, message: String) {
        match engine {
            EngineKind::Local => {
                if !self.engine_down {
                    self.engine_down = true;
                    self.emit(RenderEvent::EngineUnavailable { message });
                }
            }
            EngineKind::Volc => {
                if self.engines.throttle.halt_unavailable() {
                    self.emit(RenderEvent::CloudPaused {
                        reason: CloudPauseReason::Unavailable,
                        detail: message,
                        limited_requests: 0,
                    });
                }
            }
        }
    }

    /// 云端限流：退避并降低云端并发；超出预算时暂停云端（只通知一次）。本机引擎不会限流，
    /// 万一报了按不可用处理。
    fn backoff(
        &mut self,
        key: &str,
        sent: Sent,
        message: String,
        retry_after: Option<std::time::Duration>,
        reason: CloudPauseReason,
    ) {
        if sent.engine == EngineKind::Local {
            return self.engine_unavailable(sent.engine, message);
        }
        let throttle = &mut self.engines.throttle;
        let verdict = match reason {
            CloudPauseReason::RateLimited => {
                throttle.on_rate_limited(Instant::now(), sent.at, retry_after)
            }
            CloudPauseReason::Unavailable => {
                throttle.on_rejected(Instant::now(), sent.at, retry_after)
            }
        };
        let expired = self
            .cloud
            .retry_expired(key, self.engines.throttle.policy());
        if verdict == (Verdict::Halt { first: true })
            || (expired && self.engines.throttle.halt_unavailable())
        {
            self.emit(RenderEvent::CloudPaused {
                reason,
                detail: message,
                limited_requests: if reason == CloudPauseReason::RateLimited {
                    self.engines.throttle.limited_count()
                } else {
                    0
                },
            });
        }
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
    fn failure(&mut self, job: &Job, message: &str, max_attempts: u32) -> Result<(), ProjectError> {
        let n = match self.attempts.get(&job.id) {
            Some(&(rev, count)) if rev == job.rev => count + 1,
            _ => 1,
        };
        if n >= max_attempts {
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
