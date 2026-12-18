// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 核心推送给界面的事件。Swift 实现监听器后注册，自己切到 MainActor 再更新界面。

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum CoreEvent {
    SegmentDone { index: u32, duration_ms: u32 },
    SegmentFailed { index: u32, message: String },
}

#[uniffi::export(with_foreign)]
pub trait CoreEventListener: Send + Sync {
    fn on_event(&self, event: CoreEvent);
}
