// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 书的朗读模式（单人 / 多人，设计 §10.3）与云端选角首次发送确认（§11-6）。

use crate::errors::ProjectError;
use crate::project::Project;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NarrationMode {
    /// 单人朗读：全书用书的默认声音，不带情绪，不跑选角。
    Single,
    /// 多人演播：按角色分配声音。
    Multi,
}

impl From<aw_project::NarrationMode> for NarrationMode {
    fn from(m: aw_project::NarrationMode) -> Self {
        match m {
            aw_project::NarrationMode::Single => Self::Single,
            aw_project::NarrationMode::Multi => Self::Multi,
        }
    }
}

impl From<NarrationMode> for aw_project::NarrationMode {
    fn from(m: NarrationMode) -> Self {
        match m {
            NarrationMode::Single => Self::Single,
            NarrationMode::Multi => Self::Multi,
        }
    }
}

#[uniffi::export]
impl Project {
    pub fn narration_mode(&self) -> Result<NarrationMode, ProjectError> {
        Ok(self.lock()?.narration_mode()?.into())
    }

    /// 切换朗读模式。变了时已就绪的台词句置过时，返回句数。渲染器启动时读一次模式：
    /// 改完要重启渲染器。
    pub fn set_narration_mode(&self, mode: NarrationMode) -> Result<u32, ProjectError> {
        Ok(self.lock()?.set_narration_mode(mode.into())?)
    }

    /// 已确认可以发送本书台词做选角的主机名；没确认过为 nil。
    pub fn casting_consent_host(&self) -> Result<Option<String>, ProjectError> {
        Ok(self.lock()?.casting_consent_host()?)
    }

    /// 记下确认过的主机名（nil 清除）。只存主机名，不存地址、路径和 key。
    pub fn set_casting_consent_host(&self, host: Option<String>) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_casting_consent_host(host.as_deref())?)
    }
}
