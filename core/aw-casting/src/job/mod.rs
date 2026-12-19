// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 后台选角任务（设计 §3.4）：独立线程上按章分批调用 LLM，每批结果立即存草稿并推进游标；
//! 可暂停、续跑（从失败批开始）、取消。同一本书同时只能有一个任务（`casting.lock`）。
//! 状态：Idle → Running → Paused → PendingReview → （审核应用）→ Idle。

mod events;
mod review;
mod worker;

use std::path::Path;
use std::sync::Arc;

use aw_cloud::LlmEngine;
use aw_project::{CastingJobRow, CastingState, Project, ProjectError};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use events::{CastingEvent, CastingListener, RecentLine};
pub(crate) use review::project_roster;
pub use review::{CastingReview, ReviewCharacter, review};

use crate::lock::{CastingLock, LockResult};
use worker::Worker;

/// 选角范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastingScope {
    Book,
    Chapters(Vec<i64>),
}

/// 分批参数（设计 §3.2：每批 ≤ 40 句台词，带前文 10 行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CastingConfig {
    pub batch_dialogue: usize,
    pub context_lines: usize,
}

impl Default for CastingConfig {
    fn default() -> Self {
        Self {
            batch_dialogue: 40,
            context_lines: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CastingError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error("{0}")]
    Busy(String),
    #[error("没有可以续跑的选角任务")]
    NothingToResume,
    #[error("选角任务已停止")]
    Stopped,
    #[error("选角还没跑完，不能应用")]
    NotReviewable,
}

const BUSY: &str = "这本书已经有一个选角任务在运行";

pub(crate) enum Command {
    Pause,
    Cancel,
    Shutdown(Option<futures::channel::oneshot::Sender<()>>),
}

/// 一个正在运行的选角任务的句柄。drop 时停止（任务记为已暂停，可续跑）。
pub struct CastingRunner {
    tx: mpsc::UnboundedSender<Command>,
}

impl CastingRunner {
    /// 新建任务并开始。已有未结束的任务（或另一个任务正在运行）时返回 `Busy`。
    pub fn start(
        project_dir: &Path,
        scope: CastingScope,
        engine: Arc<dyn LlmEngine>,
        engine_label: &str,
        listener: Arc<dyn CastingListener>,
        config: CastingConfig,
    ) -> Result<Self, CastingError> {
        let lock = acquire(project_dir)?;
        let project = Project::open(project_dir)?;
        let scope_json =
            serde_json::to_string(&scope).map_err(|e| ProjectError::Invalid(e.to_string()))?;
        project
            .create_casting_job(engine_label, &scope_json)
            .map_err(|e| match e {
                ProjectError::Busy(m) => CastingError::Busy(m),
                e => e.into(),
            })?;
        Self::spawn(Worker::new(project, lock, scope, engine, listener, config))
    }

    /// 从已暂停（或上次崩溃遗留的“进行中”）的任务续跑，从游标所在的批开始。
    pub fn resume(
        project_dir: &Path,
        engine: Arc<dyn LlmEngine>,
        listener: Arc<dyn CastingListener>,
        config: CastingConfig,
    ) -> Result<Self, CastingError> {
        let lock = acquire(project_dir)?;
        let project = Project::open(project_dir)?;
        let job = project
            .casting_job()?
            .ok_or(CastingError::NothingToResume)?;
        if !matches!(job.state, CastingState::Running | CastingState::Paused) {
            return Err(CastingError::NothingToResume);
        }
        // 记录坏了不能静默扩大成整本书（可能多花很多 LLM 费用）
        let scope: CastingScope = serde_json::from_str(&job.scope_json).map_err(|_| {
            ProjectError::Invalid("选角任务的范围记录损坏，请放弃这个任务后重新开始".into())
        })?;
        project.update_casting_job(CastingState::Running, None, None)?;
        Self::spawn(Worker::new(project, lock, scope, engine, listener, config))
    }

    /// 线程起不来时任务行停在 Running，之后读成已暂停，可以续跑。
    fn spawn(worker: Worker) -> Result<Self, CastingError> {
        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("aw-casting".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                {
                    Ok(rt) => rt.block_on(worker.run(rx)),
                    Err(e) => worker.fail_to_start(&format!("选角任务启动失败：{e}")),
                }
            })
            .map_err(|e| ProjectError::Io(format!("选角线程启动失败：{e}")))?;
        Ok(Self { tx })
    }

    /// 暂停：丢弃在飞请求，任务记为已暂停。
    /// 任务线程已经结束（已推送过 Paused / ReadyForReview / Cancelled）时什么都不做、也不再推送事件。
    pub fn pause(&self) {
        let _ = self.tx.send(Command::Pause);
    }

    /// 取消：丢弃在飞请求，清空草稿和任务。
    /// 任务线程已经结束时什么都不做、不推送事件：要清掉已暂停或待审核的任务请用 `discard_casting`。
    pub fn cancel(&self) {
        let _ = self.tx.send(Command::Cancel);
    }

    /// 停止并等线程放开项目锁（任务记为已暂停）。
    pub async fn shutdown(&self) {
        let (tx, rx) = futures::channel::oneshot::channel();
        if self.tx.send(Command::Shutdown(Some(tx))).is_ok() {
            let _ = rx.await;
        }
    }
}

impl Drop for CastingRunner {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown(None));
    }
}

pub(crate) fn acquire(dir: &Path) -> Result<CastingLock, CastingError> {
    match CastingLock::try_acquire(dir)? {
        LockResult::Acquired(l) => Ok(l),
        LockResult::Busy => Err(CastingError::Busy(BUSY.into())),
    }
}

/// 任务状态。库里是“进行中”但没有任务线程持锁（App 崩溃或退出）时读成“已暂停”。
pub fn job_status(project: &Project) -> Result<Option<CastingJobRow>, ProjectError> {
    let Some(job) = project.casting_job()? else {
        return Ok(None);
    };
    if job.state == CastingState::Running
        && matches!(
            CastingLock::try_acquire(project.path())?,
            LockResult::Acquired(_)
        )
    {
        return Ok(Some(CastingJobRow {
            state: CastingState::Paused,
            ..job
        }));
    }
    Ok(Some(job))
}
