// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目上的书默认声音（导入向导和检查器里选的旁白声音）。

use crate::errors::ProjectError;
use crate::project::Project;

#[uniffi::export]
impl Project {
    /// 书的默认声音，例如 "qwen3:vivian"；没设置时为空。
    pub fn default_voice_id(&self) -> Result<Option<String>, ProjectError> {
        Ok(self.lock()?.default_voice_id()?)
    }

    /// 设置默认声音（nil 清除）。声音变了时已就绪的句子标为过时，返回标了几句。
    /// 渲染器启动时读一次默认声音：改完后请 `shutdown` 再 `start` 渲染器。
    pub fn set_default_voice_id(&self, voice_id: Option<String>) -> Result<u32, ProjectError> {
        Ok(self.lock()?.set_default_voice_id(voice_id.as_deref())?)
    }
}
