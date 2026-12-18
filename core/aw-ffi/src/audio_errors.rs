// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流和章时间线的错误。

use crate::errors::ProjectError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum AudioError {
    /// 读项目出错。
    #[error("{message}")]
    Project { message: String },
    /// 读缓存音频或拼接出错；和某一句有关时带上句子 id（可以重渲染那一句）。
    #[error("{message}")]
    Audio {
        message: String,
        segment_id: Option<i64>,
    },
    /// 参数不对（章不存在等）。
    #[error("{message}")]
    Invalid { message: String },
}

impl From<aw_dsp::DspError> for AudioError {
    fn from(e: aw_dsp::DspError) -> Self {
        Self::Audio {
            segment_id: e.segment_id(),
            message: e.to_string(),
        }
    }
}

impl From<aw_project::ProjectError> for AudioError {
    fn from(e: aw_project::ProjectError) -> Self {
        Self::Project {
            message: e.to_string(),
        }
    }
}

impl From<ProjectError> for AudioError {
    fn from(e: ProjectError) -> Self {
        Self::Project {
            message: e.to_string(),
        }
    }
}
