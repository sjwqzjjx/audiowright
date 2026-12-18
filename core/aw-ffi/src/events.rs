// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 核心推送给界面的事件。Swift 实现监听器后注册，自己切到 MainActor 再更新界面。

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum CoreEvent {
    SegmentDone { index: u32, duration_ms: u32 },
    SegmentFailed { index: u32, message: String },
    SegmentCancelled { index: u32 },
}

/// 每句结束（完成、失败或取消）时恰好推送一个事件；`render_batch` 的返回值是最终状态。
///
/// **线程约束**：`on_event` 在驱动渲染的那个线程上同步调用，必须立即返回。
/// 不要在里面阻塞（例如 `DispatchQueue.main.sync`），需要更新界面时自己派发到 `MainActor`。
/// 可以在回调里调用 `CancelToken::cancel()`。
#[uniffi::export(with_foreign)]
pub trait CoreEventListener: Send + Sync {
    fn on_event(&self, event: CoreEvent);
}
