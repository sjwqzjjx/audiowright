// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::path::Path;

use crate::{Project, ProjectError};

#[uniffi::export]
impl Project {
    /// 将当前项目的可分享数据写入尚不存在的 .awproj 目录。声音素材由上层单独确认。
    pub fn export_share_snapshot(
        &self,
        source: String,
        destination: String,
    ) -> Result<(), ProjectError> {
        Ok(self
            .lock()?
            .export_share_snapshot(Path::new(&source), Path::new(&destination))?)
    }
}
