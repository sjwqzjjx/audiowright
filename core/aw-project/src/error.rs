// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::io;

use thiserror::Error;

/// 项目操作失败的原因。信息是中文，可以直接显示。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProjectError {
    #[error("找不到项目（如果在外置盘上，请确认已经插上）")]
    NotFound,
    #[error("目标位置已经存在，不会覆盖")]
    AlreadyExists,
    #[error("没有权限访问这个位置，请在“系统设置 → 隐私与安全性 → 文件与文件夹”里检查")]
    PermissionDenied,
    #[error("项目是用更新版本的声剧坊创建的，请升级后再打开")]
    SchemaTooNew,
    #[error("项目文件已损坏：{0}")]
    Corrupt(String),
    #[error("读写项目失败：{0}")]
    Io(String),
    #[error("已取消")]
    Cancelled,
    #[error("{0}")]
    Invalid(String),
    /// 项目正被另一个渲染器使用（同一项目同一时间只能有一个渲染器）。
    #[error("{0}")]
    Busy(String),
}

impl From<io::Error> for ProjectError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                Self::PermissionDenied
            }
            io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            _ => Self::Io(e.to_string()),
        }
    }
}

impl From<rusqlite::Error> for ProjectError {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode as C;
        if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
            return Self::Invalid("找不到对应的记录".into());
        }
        match e.sqlite_error_code() {
            Some(C::NotADatabase | C::DatabaseCorrupt) => Self::Corrupt(e.to_string()),
            Some(C::PermissionDenied | C::ReadOnly | C::CannotOpen) => Self::PermissionDenied,
            _ => Self::Io(e.to_string()),
        }
    }
}
