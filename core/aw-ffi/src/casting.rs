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

impl From<CastingScope> for aw_casting::CastingScope {
    fn from(value: CastingScope) -> Self {
        match value {
            CastingScope::Book => Self::Book,
            CastingScope::Chapters { chapter_ids } => Self::Chapters(chapter_ids),
        }
    }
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
    /// 判台词之前在认识全书人物；`total` 为 0 表示正在本机扫描。`people` 是已认出的人数。
    Dossier { done: u32, total: u32, people: u32 },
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
            E::Dossier {
                done,
                total,
                people,
            } => CastingEvent::Dossier {
                done,
                total,
                people,
            },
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

/// 同一引号的多个合成片段作为一条风险展示。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingRisk {
    pub chapter_id: i64,
    pub chapter_epoch: i64,
    pub chapter: String,
    pub segment_ids: Vec<i64>,
    pub text: String,
    pub before: String,
    pub after: String,
    pub speaker: Option<String>,
    pub suggestion: Option<String>,
    pub reason: String,
    /// 不看也行：界面默认不列。
    pub minor: bool,
}

/// 只汇总数值。用量缺失保留空值，重试时间包含在对应阶段中。
#[derive(Debug, Default, Clone, Copy, uniffi::Record)]
pub struct CastingMetrics {
    pub roster_requests: u32,
    pub line_requests: u32,
    pub roster_ms: u64,
    pub line_ms: u64,
    pub input_chars: u64,
    pub output_chars: u64,
    pub review_requests: u32,
    pub logical_calls: u64,
    pub http_requests: u64,
    pub request_chars: u64,
    pub http_ms: u64,
    pub retries: u32,
    pub http_retries: u64,
    pub mode_downgrades: u64,
    pub effort_downgrades: u64,
    pub retry_wait_ms: u64,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub usage_missing: u64,
    pub queue_ms: u64,
    pub review_ms: u64,
    pub retry_ms: u64,
    pub write_ms: u64,
    pub roster_hits: u32,
    pub line_hits: u32,
    pub splits: u32,
    pub character_writes: u32,
    pub first_scene_audible_ms: Option<u64>,
    pub first_chapter_audible_ms: Option<u64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CastingBatchMetrics {
    pub chapter_id: i64,
    pub batch_no: u32,
    pub completed: bool,
    pub restored: bool,
    pub metrics: CastingMetrics,
}

/// 一个运行中的选角任务。drop 或 `shutdown` 时停止，任务记为已暂停（可续跑）。
/// 监听器被选角线程持有到线程退出：请弱引用 CastingRunner，避免循环引用。
#[derive(uniffi::Object)]
pub struct CastingRunner {
    inner: aw_casting::CastingRunner,
    started: std::time::Instant,
    scene: std::sync::OnceLock<u64>,
    chapter: std::sync::OnceLock<u64>,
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
        Self::start_with_review(project, scope, engine, engine_label, listener, false)
    }

    /// 开启后只对有疑点的批次增加至多一次局部复核。
    #[uniffi::constructor]
    pub fn start_with_review(
        project: Arc<Project>,
        scope: CastingScope,
        engine: Arc<dyn LlmEngine>,
        engine_label: String,
        listener: Arc<dyn CastingListener>,
        review: bool,
    ) -> Result<Arc<Self>, CastingError> {
        let started = std::time::Instant::now();
        let inner = aw_casting::CastingRunner::start_with_review(
            &project.path()?,
            scope.into(),
            Arc::new(ToCore(engine)),
            &engine_label,
            Arc::new(ListenerAdapter(listener)),
            aw_casting::CastingConfig::default(),
            review,
        )?;
        Ok(Arc::new(Self {
            inner,
            started,
            scene: Default::default(),
            chapter: Default::default(),
        }))
    }

    /// 从已暂停的任务续跑（可以换引擎），从失败的那一批开始；拿到任务锁后核对 `expected` 范围。
    /// 必须给出本次引擎标签：缓存按模型分开，换端点不会命中旧模型的结果。与原任务不同时任务的
    /// `engine_label` 变成“原模型 ＋ 新模型”，界面可据此提示草稿来自不止一个模型。
    #[uniffi::constructor]
    pub fn resume_labeled(
        project: Arc<Project>,
        engine: Arc<dyn LlmEngine>,
        engine_label: String,
        listener: Arc<dyn CastingListener>,
        expected: Option<CastingScope>,
    ) -> Result<Arc<Self>, CastingError> {
        let started = std::time::Instant::now();
        let inner = aw_casting::CastingRunner::resume_with_engine(
            &project.path()?,
            Arc::new(ToCore(engine)),
            &engine_label,
            Arc::new(ListenerAdapter(listener)),
            aw_casting::CastingConfig::default(),
            expected.map(Into::into).as_ref(),
        )?;
        Ok(Arc::new(Self {
            inner,
            started,
            scene: Default::default(),
            chapter: Default::default(),
        }))
    }

    /// 仅允许原任务范围内的章。其余章节先核对清单，再复用有效结果。
    #[uniffi::constructor]
    pub fn rerun_chapter(
        project: Arc<Project>,
        engine: Arc<dyn LlmEngine>,
        engine_label: String,
        listener: Arc<dyn CastingListener>,
        expected: CastingScope,
        chapter_id: i64,
    ) -> Result<Arc<Self>, CastingError> {
        let started = std::time::Instant::now();
        let inner = aw_casting::CastingRunner::rerun_chapter(
            &project.path()?,
            Arc::new(ToCore(engine)),
            &engine_label,
            Arc::new(ListenerAdapter(listener)),
            &expected.into(),
            chapter_id,
        )?;
        Ok(Arc::new(Self {
            inner,
            started,
            scene: Default::default(),
            chapter: Default::default(),
        }))
    }

    /// 由播放端确认首场或首章确实可听时调用。未收到信号时保持缺失。
    pub fn mark_audible(&self, chapter: bool) {
        let elapsed = self.started.elapsed().as_millis() as u64;
        if chapter {
            let _ = self.chapter.set(elapsed);
        } else {
            let _ = self.scene.set(elapsed);
        }
    }

    pub fn batch_metrics(&self) -> Vec<CastingBatchMetrics> {
        self.inner
            .batch_metrics()
            .into_iter()
            .map(|b| {
                let service = b.service;
                CastingBatchMetrics {
                    chapter_id: b.chapter_id,
                    batch_no: b.batch_no,
                    completed: b.completed,
                    restored: b.restored,
                    metrics: CastingMetrics {
                        roster_requests: b.roster_requests,
                        line_requests: b.line_requests,
                        review_requests: b.review_requests,
                        logical_calls: u64::from(
                            b.roster_requests + b.line_requests + b.review_requests,
                        ),
                        roster_ms: b.roster_ms,
                        line_ms: b.line_ms,
                        review_ms: b.review_ms,
                        input_chars: b.input_chars,
                        output_chars: b.output_chars,
                        queue_ms: b.queue_ms,
                        write_ms: b.write_ms,
                        retry_ms: b.retry_ms,
                        retries: b.retries,
                        roster_hits: b.roster_hits,
                        line_hits: b.line_hits,
                        character_writes: b.character_writes,
                        splits: b.splits,
                        http_requests: service.http_requests,
                        http_ms: service.http_ms,
                        request_chars: service.request_chars,
                        http_retries: service.retries,
                        mode_downgrades: service.mode_downgrades,
                        effort_downgrades: service.effort_downgrades,
                        retry_wait_ms: service.retry_wait_ms,
                        prompt_tokens: service.prompt_tokens,
                        completion_tokens: service.completion_tokens,
                        total_tokens: service.total_tokens,
                        usage_missing: service.usage_missing,
                        ..Default::default()
                    },
                }
            })
            .collect()
    }

    pub fn metrics(&self) -> CastingMetrics {
        let mut m = CastingMetrics {
            review_ms: self.inner.review_ms(),
            first_scene_audible_ms: self.scene.get().copied(),
            first_chapter_audible_ms: self.chapter.get().copied(),
            ..Default::default()
        };
        for batch in self.batch_metrics() {
            let b = batch.metrics;
            macro_rules! add {($($field:ident),*)=>{$(m.$field=m.$field.saturating_add(b.$field);)*};}
            add!(
                roster_requests,
                line_requests,
                review_requests,
                logical_calls,
                roster_ms,
                line_ms,
                review_ms,
                input_chars,
                output_chars,
                queue_ms,
                write_ms,
                retry_ms,
                retries,
                roster_hits,
                line_hits,
                splits,
                character_writes,
                http_requests,
                http_ms,
                request_chars,
                http_retries,
                mode_downgrades,
                effort_downgrades,
                retry_wait_ms,
                usage_missing
            );
            for (target, source) in [
                (&mut m.prompt_tokens, b.prompt_tokens),
                (&mut m.completion_tokens, b.completion_tokens),
                (&mut m.total_tokens, b.total_tokens),
            ] {
                if let Some(v) = source {
                    *target = Some(target.unwrap_or_default().saturating_add(v));
                }
            }
        }
        m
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
    pub scope: Option<CastingScope>,
    pub state: CastingJobState,
    pub engine_label: String,
    /// 暂停原因（中文）。
    pub error: Option<String>,
    pub started_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReviewCharacter {
    /// 内部区分键：拒绝、合并等审核决定用它指代角色（局部称谓带“〔章-批〕”后缀）。
    pub name: String,
    /// 界面显示用的名字，也是应用后工程里的角色名（不带后缀）。
    pub display_name: String,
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
    /// 其中证据不足、要用户逐条决定的（化名、双重身份、没有同时出现过），一键应用时不带上。
    #[uniffi(default = [])]
    pub doubtful_merges: Vec<MergeSuggestion>,
    /// 判为“未知”的句数（应用后说话人不变）。
    pub unknown_lines: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingDecision {
    /// 不要的新角色（名字取自审核列表）。
    pub rejected_characters: Vec<String>,
    pub accepted_merges: Vec<MergeSuggestion>,
    /// 用户在审核时自己加的角色；只有纠正用到的才会建。
    #[uniffi(default = [])]
    pub added_characters: Vec<NewCharacter>,
}

/// 审核时用户自己加的角色。名字先用 `check_new_character` 核对。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewCharacter {
    pub name: String,
    pub gender: Gender,
    pub age: AgeGroup,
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
            let scope = aw_casting::saved_scope(&j).map(|scope| match scope {
                aw_casting::CastingScope::Book => CastingScope::Book,
                aw_casting::CastingScope::Chapters(chapter_ids) => {
                    CastingScope::Chapters { chapter_ids }
                }
            });
            Some(CastingJobInfo {
                scope,
                state,
                engine_label: j.engine,
                error: j.error,
                started_at: j.started_at,
                updated_at: j.updated_at,
            })
        }))
    }

    /// 已跑过却被改动（或新打开朗读）、需要按新正文整章重选的章 id（按书中顺序）。
    /// 任务暂停时续跑会自动补跑；待审核时这些章里改过的句子不应用，保持原说话人。
    pub fn casting_redo_chapters(&self) -> Result<Vec<i64>, ProjectError> {
        Ok(self.lock()?.casting_redo_chapters()?)
    }

    /// 待审核的内容（任务暂停时也能看已识别的部分）。
    pub fn casting_review(&self) -> Result<CastingReview, ProjectError> {
        let r = aw_casting::review(&*self.lock()?)?;
        let merges = |pairs: Vec<(String, String)>| {
            pairs
                .into_iter()
                .map(|(from, into)| MergeSuggestion { from, into })
                .collect()
        };
        Ok(CastingReview {
            characters: r
                .characters
                .into_iter()
                .map(|c| ReviewCharacter {
                    name: c.name,
                    display_name: c.display_name,
                    aliases: c.aliases,
                    gender: c.gender.into(),
                    age: c.age.into(),
                    description: c.description,
                    existing_id: c.existing_id,
                    line_count: c.line_count,
                    sample_segment_id: c.sample_segment_id,
                })
                .collect(),
            merge_suggestions: merges(r.merge_suggestions),
            doubtful_merges: merges(r.doubtful_merges),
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
        self.apply_reviewed_casting(decision, options, Default::default())
    }

    /// 核对审核时自己取的角色名，返回整理后的名字；为空、保留或重名时抛出原因。
    pub fn check_new_character(&self, name: String) -> Result<String, ProjectError> {
        Ok(aw_casting::check_new_character(&*self.lock()?, &name)?)
    }

    pub fn casting_risks(&self) -> Result<Vec<CastingRisk>, ProjectError> {
        Ok(aw_casting::review_risks(&*self.lock()?)?
            .into_iter()
            .map(|r| CastingRisk {
                chapter_id: r.chapter_id,
                chapter_epoch: r.chapter_epoch,
                chapter: r.chapter,
                segment_ids: r.segment_ids,
                text: r.text,
                before: r.before,
                after: r.after,
                speaker: r.speaker,
                suggestion: r.suggestion,
                reason: r.reason,
                minor: r.minor,
            })
            .collect())
    }

    pub fn apply_reviewed_casting(
        &self,
        decision: CastingDecision,
        options: VoiceAssignOptions,
        corrections: std::collections::HashMap<i64, String>,
    ) -> Result<ApplyCastingResult, CastingError> {
        self.apply_review_at_version(decision, options, corrections, self.review_version()?)
    }

    pub fn apply_review_at_version(
        &self,
        decision: CastingDecision,
        options: VoiceAssignOptions,
        corrections: std::collections::HashMap<i64, String>,
        version: i64,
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
            catalog: aw_casting::voice_catalog(),
        };
        let decision = decision.into();
        let s = aw_casting::apply_review_at_version(&p, &decision, &ctx, &corrections, version)?;
        Ok(ApplyCastingResult {
            created_characters: s.created,
            updated_segments: s.updated_segments,
            voices_assigned: s.voices_assigned,
        })
    }

    /// 只从当前声音库分配固定版本。空库时保留未绑定状态。
    /// `preferred`：审核列表里的角色名 → 试听用过的声音，仍可用就原样写入，听到的就是配上的。
    pub fn apply_clone_review(
        &self,
        decision: CastingDecision,
        corrections: std::collections::HashMap<i64, String>,
        version: i64,
        voices: Vec<LibraryVoice>,
        preferred: std::collections::HashMap<String, String>,
    ) -> Result<ApplyCastingResult, CastingError> {
        let p = self.lock()?;
        let narrator = p.default_voice_id()?;
        let voices: Vec<_> = clones(voices);
        let preferred = preferred
            .into_iter()
            .filter(|(_, id)| voices.iter().any(|v| v.id == *id))
            .collect();
        let s = aw_casting::apply_with_assignment(
            &p,
            &decision.into(),
            &corrections,
            version,
            &preferred,
            &|roles, _| aw_casting::assign_library_voices(roles, &voices, narrator.as_deref()),
        )?;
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

impl From<CastingDecision> for aw_casting::ReviewDecision {
    fn from(decision: CastingDecision) -> Self {
        Self {
            rejected_characters: decision.rejected_characters,
            accepted_merges: decision
                .accepted_merges
                .into_iter()
                .map(|m| (m.from, m.into))
                .collect(),
            added_characters: decision
                .added_characters
                .into_iter()
                .map(|c| aw_casting::NewCharacter {
                    name: c.name,
                    gender: c.gender.into(),
                    age: c.age.into(),
                })
                .collect(),
        }
    }
}

/// 声音库里一个可以分配的声音。用户自己的克隆没有性别和年龄，填未知。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LibraryVoice {
    pub id: String,
    pub gender: Gender,
    pub age: AgeGroup,
    /// 声音的语言与书一致。
    pub native: bool,
    /// 更适合旁白、说书或逗趣，不优先配给角色。
    pub off_role: bool,
    /// 听起来相近的声音 id。
    pub similar: Vec<String>,
}

/// 等待配声音的角色。名字在一次调用里不能重复。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceRole {
    pub name: String,
    pub gender: Gender,
    pub age: AgeGroup,
    pub line_count: u32,
    /// 已有的声音：保留，并让其他角色避开。
    pub voice_id: Option<String>,
}

/// 审核时的试听用它预先配好声音，规则与 `apply_clone_review` 相同。返回角色名 → 声音 id，不含已有声音的角色。
#[uniffi::export]
pub fn assign_library_voices(
    roles: Vec<VoiceRole>,
    voices: Vec<LibraryVoice>,
    narrator: Option<String>,
) -> std::collections::HashMap<String, String> {
    let candidates: Vec<_> = (0i64..)
        .zip(&roles)
        .map(|(id, r)| aw_project::VoiceCandidate {
            id,
            name: r.name.clone(),
            gender: r.gender.into(),
            age: r.age.into(),
            line_count: r.line_count,
            voice_id: r.voice_id.clone(),
        })
        .collect();
    aw_casting::assign_library_voices(&candidates, &clones(voices), narrator.as_deref())
        .into_iter()
        .filter_map(|(id, voice)| {
            Some((candidates.iter().find(|c| c.id == id)?.name.clone(), voice))
        })
        .collect()
}

/// 选角只用克隆声音。
fn clones(voices: Vec<LibraryVoice>) -> Vec<aw_casting::LibraryVoice> {
    voices
        .into_iter()
        .filter(|v| v.id.starts_with("clone:"))
        .map(|v| aw_casting::LibraryVoice {
            id: v.id,
            gender: v.gender.into(),
            age: v.age.into(),
            native: v.native,
            off_role: v.off_role,
            similar: v.similar,
        })
        .collect()
}
