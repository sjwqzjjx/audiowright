// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导入和项目的错误类型。每个变体都带一条中文 `message`，Swift 端可以直接显示。

/// 导入（解析源文件、编辑预览）失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ImportError {
    #[error("{message}")]
    UnsupportedFormat { message: String },
    #[error("{message}")]
    Corrupt { message: String },
    /// 书有 DRM 版权保护（商店买的加密 EPUB / MOBI / AZW3）。
    #[error("{message}")]
    Protected { message: String },
    #[error("{message}")]
    Encoding { message: String },
    #[error("{message}")]
    Io { message: String },
    #[error("{message}")]
    Cancelled { message: String },
    /// 预览编辑不合法（节点不存在、拆分位置越界等）。
    #[error("{message}")]
    InvalidEdit { message: String },
}

impl From<aw_import::ImportError> for ImportError {
    fn from(e: aw_import::ImportError) -> Self {
        let message = e.to_string();
        match e {
            aw_import::ImportError::UnsupportedFormat | aw_import::ImportError::Unsupported(_) => {
                Self::UnsupportedFormat { message }
            }
            aw_import::ImportError::Corrupt(_) => Self::Corrupt { message },
            aw_import::ImportError::Protected => Self::Protected { message },
            aw_import::ImportError::Encoding(_) => Self::Encoding { message },
            aw_import::ImportError::Io(_) => Self::Io { message },
            aw_import::ImportError::Cancelled => Self::Cancelled { message },
        }
    }
}

impl From<aw_import::EditError> for ImportError {
    fn from(e: aw_import::EditError) -> Self {
        Self::InvalidEdit {
            message: e.to_string(),
        }
    }
}

/// 项目（建立、打开、读写）失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ProjectError {
    #[error("{message}")]
    NotFound { message: String },
    #[error("{message}")]
    AlreadyExists { message: String },
    #[error("{message}")]
    PermissionDenied { message: String },
    #[error("{message}")]
    SchemaTooNew { message: String },
    #[error("{message}")]
    Corrupt { message: String },
    #[error("{message}")]
    Io { message: String },
    #[error("{message}")]
    Cancelled { message: String },
    #[error("{message}")]
    Invalid { message: String },
    /// 项目已经有一个渲染器在运行（先 `shutdown` 旧的再 `start`）。
    #[error("{message}")]
    Busy { message: String },
}

impl From<aw_project::ProjectError> for ProjectError {
    fn from(e: aw_project::ProjectError) -> Self {
        use aw_project::ProjectError as E;
        let message = e.to_string();
        match e {
            E::NotFound => Self::NotFound { message },
            E::AlreadyExists => Self::AlreadyExists { message },
            E::PermissionDenied => Self::PermissionDenied { message },
            E::SchemaTooNew => Self::SchemaTooNew { message },
            E::Corrupt(_) => Self::Corrupt { message },
            E::Io(_) | E::StorageFull | E::StorageUnavailable => Self::Io { message },
            E::Cancelled => Self::Cancelled { message },
            E::Invalid(_) => Self::Invalid { message },
            E::Busy(_) => Self::Busy { message },
        }
    }
}

impl ProjectError {
    pub(crate) fn internal(detail: &str) -> Self {
        Self::Io {
            message: format!("内部错误：{detail}"),
        }
    }
}
