// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务（设计 §3.4）：在 Rust 后台线程上分批调用 LLM，推送进度；可暂停、续跑、取消；
//! 跑完进入“待审核”，`Project.casting_review` 看结果，`Project.apply_casting` 应用。
//! 同一本书同时只能有一个选角任务。

use std::sync::Arc;

use crate::casting_types::{AgeGroup, Gender};
use crate::errors::ProjectError;
use crate::llm::{LlmEngine, ToCore};
use crate::project::Project;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CastingScope {
    Book,
    Chapters { chapter_ids: Vec<i64> },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecentLine {
    /// 说话人；未知时为“未知” / “Unknown”。
    pub speaker: String,
    /// 台词前 30 个字。
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CastingEvent {
    /// 每完成一批一次；`recent` 是本批最后至多 5 句台词。
    Progress {
        done_batches: u32,
        total_batches: u32,
        recent: Vec<RecentLine>,
    },
    /// 已暂停（用户暂停、网络错误、LLM 输出不合格……）；已完成批保留，可以 `resume`。
    Paused { reason: String },
    /// 全部跑完，等待审核。
    ReadyForReview {
        new_characters: u32,
        merge_suggestions: u32,
    },
    /// 已取消，草稿已清空。
    Cancelled,
}

/// **线程约束**：在选角线程上同步调用，必须立即返回；更新界面请自己派发到 MainActor。
#[uniffi::export(with_foreign)]
pub trait CastingListener: Send + Sync {
    fn on_event(&self, event: CastingEvent);
}

struct ListenerAdapter(Arc<dyn CastingListener>);

impl aw_casting::CastingListener for ListenerAdapter {
    fn on_event(&self, e: aw_casting::CastingEvent) {
        use aw_casting::CastingEvent as E;
        self.0.on_event(match e {
            E::Progress {
                done_batches,
                total_batches,
                recent,
            } => CastingEvent::Progress {
                done_batches,
                total_batches,
                recent: recent
                    .into_iter()
                    .map(|r| RecentLine {
                        speaker: r.speaker,
                        text: r.text,
                    })
                    .collect(),
            },
            E::Paused { reason } => CastingEvent::Paused { reason },
            E::ReadyForReview {
                new_characters,
                merge_suggestions,
            } => CastingEvent::ReadyForReview {
                new_characters,
                merge_suggestions,
            },
            E::Cancelled => CastingEvent::Cancelled,
        });
    }
}

/// 选角失败。每个变体带中文 `message`。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum CastingError {
    #[error("{message}")]
    Project { message: String },
    /// 这本书已经有选角任务（正在运行，或还没应用 / 放弃）。
    #[error("{message}")]
    Busy { message: String },
    #[error("{message}")]
    NothingToResume { message: String },
    /// 任务不在“待审核”状态，不能应用。
    #[error("{message}")]
    NotReviewable { message: String },
    #[error("{message}")]
    Stopped { message: String },
}

impl From<aw_casting::CastingError> for CastingError {
    fn from(e: aw_casting::CastingError) -> Self {
        use aw_casting::CastingError as E;
        let message = e.to_string();
        match e {
            E::Project(aw_project::ProjectError::Busy(_)) | E::Busy(_) => Self::Busy { message },
            E::Project(_) => Self::Project { message },
            E::NothingToResume => Self::NothingToResume { message },
            E::NotReviewable => Self::NotReviewable { message },
            E::Stopped => Self::Stopped { message },
        }
    }
}

impl From<ProjectError> for CastingError {
    fn from(e: ProjectError) -> Self {
        Self::Project {
            message: e.to_string(),
        }
    }
}

impl From<aw_project::ProjectError> for CastingError {
    fn from(e: aw_project::ProjectError) -> Self {
        Self::Project {
            message: e.to_string(),
        }
    }
}

/// 一个运行中的选角任务。drop 或 `shutdown` 时停止，任务记为已暂停（可续跑）。
/// 监听器被选角线程持有到线程退出：请弱引用 CastingRunner，避免循环引用。
#[derive(uniffi::Object)]
pub struct CastingRunner {
    inner: aw_casting::CastingRunner,
}

#[uniffi::export]
impl CastingRunner {
    /// 新建选角任务并在后台开始。`engine_label` 记在任务里给界面显示（如 "OpenAI 兼容 · deepseek-chat"）。
    #[uniffi::constructor]
    pub fn start(
        project: Arc<Project>,
        scope: CastingScope,
        engine: Arc<dyn LlmEngine>,
        engine_label: String,
        listener: Arc<dyn CastingListener>,
    ) -> Result<Arc<Self>, CastingError> {
        let scope = match scope {
            CastingScope::Book => aw_casting::CastingScope::Book,
            CastingScope::Chapters { chapter_ids } => {
                aw_casting::CastingScope::Chapters(chapter_ids)
            }
        };
        let inner = aw_casting::CastingRunner::start(
            &project.path()?,
            scope,
            Arc::new(ToCore(engine)),
            &engine_label,
            Arc::new(ListenerAdapter(listener)),
            aw_casting::CastingConfig::default(),
        )?;
        Ok(Arc::new(Self { inner }))
    }

    /// 从已暂停的任务续跑（可以换引擎），从失败的那一批开始。
    #[uniffi::constructor]
    pub fn resume(
        project: Arc<Project>,
        engine: Arc<dyn LlmEngine>,
        listener: Arc<dyn CastingListener>,
    ) -> Result<Arc<Self>, CastingError> {
        let inner = aw_casting::CastingRunner::resume(
            &project.path()?,
            Arc::new(ToCore(engine)),
            Arc::new(ListenerAdapter(listener)),
            aw_casting::CastingConfig::default(),
        )?;
        Ok(Arc::new(Self { inner }))
    }

    /// 暂停：丢弃在飞请求，推送 `Paused`。任务已结束（已收到终态事件）时什么都不做、不推送。
    pub fn pause(&self) {
        self.inner.pause();
    }

    /// 取消：丢弃在飞请求，清空草稿，推送 `Cancelled`。任务已结束时什么都不做、不推送：
    /// 要清掉已暂停或待审核的任务请用 `Project.discard_casting`。
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    /// 停止并等线程退出（任务记为已暂停）。
    pub async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CastingJobState {
    Running,
    Paused,
    PendingReview,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingJobInfo {
    pub state: CastingJobState,
    pub engine_label: String,
    /// 暂停原因（中文）。
    pub error: Option<String>,
    pub started_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReviewCharacter {
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    /// 已有角色的 id；新角色为 nil。
    pub existing_id: Option<i64>,
    pub line_count: u32,
    /// 第一句判给它的台词（试听用）。
    pub sample_segment_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MergeSuggestion {
    /// 建议把 `from` 并进 `into`。
    pub from: String,
    pub into: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingReview {
    /// 新角色在前（按台词数降序），已有角色在后。
    pub characters: Vec<ReviewCharacter>,
    pub merge_suggestions: Vec<MergeSuggestion>,
    /// 判为“未知”的句数（应用后说话人不变）。
    pub unknown_lines: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingDecision {
    /// 不要的新角色（名字取自审核列表）。
    pub rejected_characters: Vec<String>,
    pub accepted_merges: Vec<MergeSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceAssignOptions {
    /// 旁白的声音（不分给角色）；nil 用书的默认声音。
    pub narrator_voice_id: Option<String>,
    /// 只用本机声音。
    pub local_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ApplyCastingResult {
    pub created_characters: u32,
    pub updated_segments: u32,
    pub voices_assigned: u32,
}

#[uniffi::export]
impl Project {
    /// 选角任务状态；没有任务为 nil。App 崩溃遗留的“进行中”读成 Paused。
    pub fn casting_job(&self) -> Result<Option<CastingJobInfo>, ProjectError> {
        let p = self.lock()?;
        Ok(aw_casting::job_status(&p)?.and_then(|j| {
            let state = match j.state {
                aw_project::CastingState::Running => CastingJobState::Running,
                aw_project::CastingState::Paused => CastingJobState::Paused,
                aw_project::CastingState::PendingReview => CastingJobState::PendingReview,
                aw_project::CastingState::Idle => return None,
            };
            Some(CastingJobInfo {
                state,
                engine_label: j.engine,
                error: j.error,
                started_at: j.started_at,
                updated_at: j.updated_at,
            })
        }))
    }

    /// 待审核的内容（任务暂停时也能看已识别的部分）。
    pub fn casting_review(&self) -> Result<CastingReview, ProjectError> {
        let r = aw_casting::review(&*self.lock()?)?;
        Ok(CastingReview {
            characters: r
                .characters
                .into_iter()
                .map(|c| ReviewCharacter {
                    name: c.name,
                    aliases: c.aliases,
                    gender: c.gender.into(),
                    age: c.age.into(),
                    description: c.description,
                    existing_id: c.existing_id,
                    line_count: c.line_count,
                    sample_segment_id: c.sample_segment_id,
                })
                .collect(),
            merge_suggestions: r
                .merge_suggestions
                .into_iter()
                .map(|(from, into)| MergeSuggestion { from, into })
                .collect(),
            unknown_lines: r.unknown_lines,
        })
    }

    /// 应用审核结果（一个事务），再给还没有声音的角色自动分配声音。
    /// 改了说话人 / 情绪的句子置过时（跳过手动锁定的句子）。渲染器正在运行时请之后 `resume`。
    pub fn apply_casting(
        &self,
        decision: CastingDecision,
        options: VoiceAssignOptions,
    ) -> Result<ApplyCastingResult, CastingError> {
        let p = self.lock()?;
        let lang = p.book()?.language;
        let narrator = match options.narrator_voice_id {
            Some(v) => Some(v),
            None => p.default_voice_id()?,
        };
        let ctx = aw_casting::AssignContext {
            lang,
            narrator_voice: narrator.as_deref(),
            local_only: options.local_only,
            catalog: aw_casting::builtin_voices(),
        };
        let decision = aw_casting::ReviewDecision {
            rejected_characters: decision.rejected_characters,
            accepted_merges: decision
                .accepted_merges
                .into_iter()
                .map(|m| (m.from, m.into))
                .collect(),
        };
        let s = aw_casting::apply_review(&p, &decision, &ctx)?;
        Ok(ApplyCastingResult {
            created_characters: s.created,
            updated_segments: s.updated_segments,
            voices_assigned: s.voices_assigned,
        })
    }

    /// 放弃选角任务（清空草稿）。任务正在运行时抛 Busy：先 `cancel`。
    pub fn discard_casting(&self) -> Result<(), CastingError> {
        Ok(aw_casting::discard_casting(&*self.lock()?)?)
    }
}
