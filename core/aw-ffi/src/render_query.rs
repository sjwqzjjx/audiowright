// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目上的渲染进度查询：章 / 卷 / 全书状态、队列面板、句子的音频文件、换模型后标 Stale。
//! 都是聚合 SQL，毫秒级；渲染器在另一条连接上写，互不阻塞（WAL）。

use crate::errors::ProjectError;
use crate::project::Project;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct RenderStatus {
    pub total: u32,
    pub ready: u32,
    pub failed: u32,
    pub rendering: u32,
    /// 还没就绪部分的预计音频时长（毫秒）。
    pub est_remaining_ms: u64,
}

impl From<aw_project::RenderStatus> for RenderStatus {
    fn from(s: aw_project::RenderStatus) -> Self {
        Self {
            total: s.total,
            ready: s.ready,
            failed: s.failed,
            rendering: s.rendering,
            est_remaining_ms: s.est_remaining_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JobState {
    Queued,
    Done,
    Cancelled,
}

/// 队列面板的一行。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedChapter {
    pub chapter_id: i64,
    pub title: String,
    pub volume_title: Option<String>,
    pub ready: u32,
    pub total: u32,
    pub state: JobState,
}

/// 队列面板一个标签页的前若干章，以及两个标签页各自的总章数。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuePage {
    pub chapters: Vec<QueuedChapter>,
    pub queued: u32,
    pub done: u32,
}

fn queued(q: aw_project::QueuedChapter) -> QueuedChapter {
    QueuedChapter {
        chapter_id: q.chapter_id,
        title: q.title,
        volume_title: q.volume_title,
        ready: q.ready,
        total: q.total,
        state: match q.state {
            aw_project::JobState::Queued => JobState::Queued,
            aw_project::JobState::Done => JobState::Done,
            aw_project::JobState::Cancelled => JobState::Cancelled,
        },
    }
}

/// 就绪成品的声音和模型版本。模型标识保留完整的“档位@快照”，风格是实际生效的参数。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RenderManifest {
    pub render_key: String,
    pub key_version: u32,
    pub voice_id: String,
    pub voice_revision: u32,
    pub reference_fingerprint: Option<String>,
    pub model_profile: String,
    pub model_id: String,
    pub model_version: String,
    pub engine: String,
    pub language: String,
    pub seed: u64,
    pub style: Option<String>,
    pub degraded: bool,
}

impl From<aw_project::RenderManifest> for RenderManifest {
    fn from(m: aw_project::RenderManifest) -> Self {
        Self {
            degraded: m.degraded(),
            model_version: m.model_version().to_owned(),
            render_key: m.render_key,
            key_version: m.key_version,
            voice_id: m.voice_id,
            voice_revision: m.voice_revision,
            reference_fingerprint: m.reference_fingerprint,
            model_profile: m.model_profile,
            model_id: m.model_id,
            engine: m.engine,
            language: m.language,
            seed: m.seed,
            style: m.style,
        }
    }
}

#[uniffi::export]
impl Project {
    /// 旧项目中没有记录清单的成品返回空。
    pub fn render_manifest(&self, segment_id: i64) -> Result<Option<RenderManifest>, ProjectError> {
        Ok(self.lock()?.render_manifest(segment_id)?.map(Into::into))
    }

    /// 指定系列中由高档回落低档的就绪句数。
    pub fn degraded_ids(&self, model_profile: String) -> Result<Vec<i64>, ProjectError> {
        Ok(self.lock()?.degraded_ids(&model_profile)?)
    }

    pub fn degraded_count(&self, model_profile: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.degraded_count(&model_profile)?)
    }

    /// 仅升级降级句。停止渲染器后调用，再按同一目标档位启动并排队。
    pub fn mark_degraded_stale(&self, model_profile: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.mark_degraded_stale(&model_profile)?)
    }

    /// 一章全部句子的渲染状态。
    pub fn chapter_render_status(&self, chapter_id: i64) -> Result<RenderStatus, ProjectError> {
        Ok(self.lock()?.chapter_render_status(chapter_id)?.into())
    }

    /// 一卷里朗读的章。
    pub fn volume_render_status(&self, volume_id: i64) -> Result<RenderStatus, ProjectError> {
        Ok(self.lock()?.volume_render_status(volume_id)?.into())
    }

    /// 全书朗读的章。
    pub fn book_render_status(&self) -> Result<RenderStatus, ProjectError> {
        Ok(self.lock()?.book_render_status()?.into())
    }

    /// 队列面板：排队中的在前（按调度顺序），其余按排队时间倒序。
    pub fn queue(&self) -> Result<Vec<QueuedChapter>, ProjectError> {
        Ok(self.lock()?.queue()?.into_iter().map(queued).collect())
    }

    /// 队列面板的一个标签页：处于 `state` 的前 `limit` 章，`first` 里的章排最前。
    pub fn queue_page(
        &self,
        state: JobState,
        first: Vec<i64>,
        limit: u32,
    ) -> Result<QueuePage, ProjectError> {
        let state = match state {
            JobState::Queued => aw_project::JobState::Queued,
            JobState::Done => aw_project::JobState::Done,
            JobState::Cancelled => aw_project::JobState::Cancelled,
        };
        let page = self.lock()?.queue_page(state, &first, limit)?;
        Ok(QueuePage {
            chapters: page.chapters.into_iter().map(queued).collect(),
            queued: page.queued,
            done: page.done,
        })
    }

    /// 就绪且缓存文件存在时返回音频文件的绝对路径（WAV，播放和拼接用）。
    pub fn segment_audio_path(&self, segment_id: i64) -> Result<Option<String>, ProjectError> {
        Ok(self
            .lock()?
            .segment_audio_path(segment_id)?
            .map(|p| p.to_string_lossy().into_owned()))
    }

    /// 切换本系列的请求档位或快照。保留成品时跳过，预设和克隆分别传入对应模型。
    pub fn mark_stale_unless_profile(&self, model_profile: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.mark_stale_unless_profile(&model_profile)?)
    }
}
