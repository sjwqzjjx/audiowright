// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 试听计划（设计 §11-2）、云端声音换成本机声音、角色示例台词。

use crate::errors::ProjectError;
use crate::project::Project;
use crate::renderer::Renderer;

/// 一章的试听句（按出现顺序）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PreviewChapter {
    pub chapter_id: i64,
    pub segment_ids: Vec<i64>,
}

#[uniffi::export]
impl Project {
    /// 朗读章按章序：多人模式每章开头 1 句旁白 + 台词最多的 2 个角色各 1 句，单人模式每章 2 句。
    /// 交给 `Renderer.enqueue_preview` 合成，结果进正常缓存。
    pub fn preview_plan(&self) -> Result<Vec<PreviewChapter>, ProjectError> {
        Ok(self
            .lock()?
            .preview_plan()?
            .into_iter()
            .map(|c| PreviewChapter {
                chapter_id: c.chapter_id,
                segment_ids: c.segment_ids,
            })
            .collect())
    }

    /// 本书用到的云端声音（书默认、角色、单句换声音），去重。
    pub fn cloud_voices_in_use(&self) -> Result<Vec<String>, ProjectError> {
        Ok(self.lock()?.cloud_voices_in_use()?)
    }

    /// 把 `from` 声音在书默认、角色、单句换声音里全部换成 `to`，返回置过时的句数。
    /// 书默认可能变了：调完要重启渲染器。
    pub fn replace_voice(&self, from: String, to: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.replace_voice(&from, &to)?)
    }

    /// 角色的第一句台词（试听用）；没有台词为 nil。
    pub fn character_sample_segment(&self, character_id: i64) -> Result<Option<i64>, ProjectError> {
        Ok(self.lock()?.character_sample_segment(character_id)?)
    }
}

#[uniffi::export]
impl Renderer {
    /// 试听计划：这些句子在“换一版”之后优先合成（不排章），已就绪的跳过。只发消息、立即返回。
    pub fn enqueue_preview(&self, segment_ids: Vec<i64>) {
        self.inner.enqueue_preview(segment_ids);
    }
}
