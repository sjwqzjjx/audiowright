// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角锁：项目包里的 `casting.lock` 加 flock 独占锁，同一本书同时只能有一个选角任务
//! （同进程第二次加锁同样冲突）。进程崩溃时操作系统自动释放。

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use aw_project::ProjectError;

pub const CASTING_LOCK_FILE: &str = "casting.lock";

#[derive(Debug)]
pub(crate) struct CastingLock(#[allow(dead_code)] File);

pub(crate) enum LockResult {
    Acquired(CastingLock),
    Busy,
}

impl CastingLock {
    pub fn try_acquire(project_dir: &Path) -> Result<LockResult, ProjectError> {
        if !project_dir.is_dir() {
            return Err(ProjectError::NotFound);
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(project_dir.join(CASTING_LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(LockResult::Acquired(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(LockResult::Busy),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}
