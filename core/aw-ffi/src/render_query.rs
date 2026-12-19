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

#[uniffi::export]
impl Project {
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

    /// 就绪且缓存文件存在时返回音频文件的绝对路径（WAV，播放和拼接用）。
    pub fn segment_audio_path(&self, segment_id: i64) -> Result<Option<String>, ProjectError> {
        Ok(self
            .lock()?
            .segment_audio_path(segment_id)?
            .map(|p| p.to_string_lossy().into_owned()))
    }

    /// 用户换了模型档位：不是用这个档位合成的就绪句标为 Stale，返回句数。之后用新档位
    /// （`RendererConfig.model_profile`）启动渲染器并重新排队，这些句子会真正重新合成。
    pub fn mark_stale_unless_profile(&self, model_profile: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.mark_stale_unless_profile(&model_profile)?)
    }
}
