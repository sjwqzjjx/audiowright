// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::io;

use aw_text::sys_error::{StorageFault, io_message, storage_fault};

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
    /// 磁盘满（ENOSPC、SQLITE_FULL）。
    #[error("{}", aw_text::sys_error::STORAGE_FULL_MESSAGE)]
    StorageFull,
    /// 外置盘断开、卷只读、读写硬件错误（EIO、EROFS、SQLITE_IOERR）。
    #[error("{}", aw_text::sys_error::STORAGE_UNAVAILABLE_MESSAGE)]
    StorageUnavailable,
    #[error("已取消")]
    Cancelled,
    #[error("{0}")]
    Invalid(String),
    /// 项目正被另一个渲染器使用（同一项目同一时间只能有一个渲染器）。
    #[error("{0}")]
    Busy(String),
}

impl ProjectError {
    /// 存放位置的环境级故障（磁盘满、外置盘断开）：重试单句没用，要暂停等用户处理。
    pub fn is_storage(&self) -> bool {
        matches!(self, Self::StorageFull | Self::StorageUnavailable)
    }
}

impl From<StorageFault> for ProjectError {
    fn from(f: StorageFault) -> Self {
        match f {
            StorageFault::Full => Self::StorageFull,
            StorageFault::Unavailable => Self::StorageUnavailable,
        }
    }
}

impl From<io::Error> for ProjectError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::PermissionDenied => return Self::PermissionDenied,
            io::ErrorKind::AlreadyExists => return Self::AlreadyExists,
            _ => {}
        }
        match storage_fault(&e) {
            Some(f) => f.into(),
            None => Self::Io(io_message(&e)),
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
            Some(C::NotADatabase | C::DatabaseCorrupt) => {
                // 磁盘被拔掉后读到的是空内容，SQLite 也报损坏，见 `Project::explain`
                Self::Corrupt(
                    "项目数据库无法识别或已损坏（如果在外置盘上，请确认磁盘已连接，再关闭并重新打开工程）".into(),
                )
            }
            Some(C::PermissionDenied | C::CannotOpen) => Self::PermissionDenied,
            Some(C::DiskFull) => Self::StorageFull,
            Some(C::SystemIoFailure | C::ReadOnly) => Self::StorageUnavailable,
            Some(C::DatabaseBusy | C::DatabaseLocked) => {
                Self::Io("项目正被占用，请稍后重试".into())
            }
            Some(code) => Self::Io(format!("数据库出错（{code:?}）")),
            None => Self::Io(format!("数据库出错（{e}）")),
        }
    }
}
