// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目级渲染锁：项目包里的 `render.lock` 加 flock 独占锁。同一项目同一时间只能有一个渲染器
//! （同进程第二次打开同样冲突）；进程退出或崩溃时操作系统自动释放，不会留下死锁。

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use aw_project::ProjectError;

pub const LOCK_FILE: &str = "render.lock";

/// 持有期间独占；drop 时关闭文件即释放。
#[derive(Debug)]
pub(crate) struct RenderLock(#[allow(dead_code)] File);

impl RenderLock {
    pub fn acquire(project_dir: &Path) -> Result<Self, ProjectError> {
        if !project_dir.is_dir() {
            return Err(ProjectError::NotFound);
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(project_dir.join(LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(TryLockError::WouldBlock) => Err(ProjectError::Busy(
                "这个项目已经有一个渲染器在运行，请先停止它".into(),
            )),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}
