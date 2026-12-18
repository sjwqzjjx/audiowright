// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Rust 核心对外的 UniFFI 导出层。M0 阶段只包含验证跨语言 async 回调所需的最小接口。

mod engine;
mod events;
mod render;

pub use engine::{EngineError, TtsAudio, TtsEngine, TtsRequest};
pub use events::{CoreEvent, CoreEventListener};
pub use render::{CancelToken, RenderError, RenderItem, RenderResult, render_batch};

uniffi::setup_scaffolding!("awcore");
