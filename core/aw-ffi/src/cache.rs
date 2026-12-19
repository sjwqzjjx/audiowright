// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目缓存占用（设置 → 存放位置 → 清理缓存）。真正清理走 `Renderer::gc_cache`，
//! 在渲染线程上做，不会和正在写的缓存文件冲突。

use crate::errors::ProjectError;
use crate::project::Project;

/// 缓存占用：全部文件和其中可以清理掉的部分（不被任何句子引用的旧版本、写了一半的临时文件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CacheUsage {
    pub total_files: u32,
    pub total_bytes: u64,
    pub reclaimable_files: u32,
    pub reclaimable_bytes: u64,
}

#[uniffi::export]
impl Project {
    /// 统计缓存占用，不删除任何文件。用自己的只读连接读引用表、再遍历缓存目录，
    /// 不占界面共用的连接；大项目要几秒，请在后台线程调用。
    pub fn cache_usage(&self) -> Result<CacheUsage, ProjectError> {
        let reader = self.open_reader()?;
        let keys = reader.referenced_render_keys()?;
        let u = aw_render::AudioCache::new(reader.path())
            .usage(&keys)
            .map_err(aw_project::ProjectError::from)?;
        Ok(CacheUsage {
            total_files: u.total_files,
            total_bytes: u.total_bytes,
            reclaimable_files: u.reclaimable_files,
            reclaimable_bytes: u.reclaimable_bytes,
        })
    }
}
