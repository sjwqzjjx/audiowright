// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 批量渲染：按并发上限调用 TtsEngine，结果按输入顺序返回。

use crate::engine::TtsAudio;

#[derive(Debug, Clone, uniffi::Record)]
pub struct RenderResult {
    pub index: u32,
    pub audio: Option<TtsAudio>,
    pub error: Option<RenderError>,
}

/// 单句失败的原因。`message` 是引擎给的原始信息，界面文案由 Swift 侧本地化。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RenderError {
    Cancelled,
    Unavailable { message: String },
    Failed { message: String },
}

impl From<EngineError> for RenderError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Cancelled => Self::Cancelled,
            EngineError::Unavailable { message } => Self::Unavailable { message },
            EngineError::Failed { message } | EngineError::TimedOut { message } => {
                Self::Failed { message }
            }
        }
    }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;

use crate::engine::{EngineError, TtsEngine, TtsRequest};
use crate::events::{CoreEvent, CoreEventListener};

/// 显式取消令牌。UniFFI 不会把 Swift 的 Task 取消传到 Rust，
/// 所以由调用方在 `withTaskCancellationHandler` 里调用 `cancel()`。
#[derive(Debug, Default, uniffi::Object)]
pub struct CancelToken {
    cancelled: AtomicBool,
}

#[uniffi::export]
impl CancelToken {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl CancelToken {
    /// 给 Rust 内部的同步代码（如建项目）直接检查用。
    pub(crate) fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

/// 一句待合成的文本及其声音、语言、seed。
#[derive(Debug, Clone, uniffi::Record)]
pub struct RenderItem {
    pub text: String,
    pub voice_id: String,
    pub language: String,
    pub seed: u64,
}

/// 按 `concurrency`（0 视为 1）并发合成 `items`，结果按输入顺序返回。
/// 单句失败不影响其他句；每句结束时向 `listener` 推送一个事件。
/// 取消后尚未开始的句子不再调用引擎，结果是 `RenderError::Cancelled` 并推送 `SegmentCancelled`；
/// 已经在合成的句子会跑完并照常推送 `SegmentDone`。
/// 并发数由调用方取服务的通道数；取消在句与句之间生效（设计文档 §5.9）。
#[uniffi::export]
pub async fn render_batch(
    engine: Arc<dyn TtsEngine>,
    listener: Arc<dyn CoreEventListener>,
    items: Vec<RenderItem>,
    concurrency: u32,
    cancel: Arc<CancelToken>,
) -> Vec<RenderResult> {
    let limit = usize::try_from(concurrency.max(1)).unwrap_or(1);
    let mut results: Vec<RenderResult> = futures::stream::iter(items.into_iter().enumerate())
        .map(|(i, item)| {
            let engine = Arc::clone(&engine);
            let listener = Arc::clone(&listener);
            let cancel = Arc::clone(&cancel);
            async move {
                let index = u32::try_from(i).unwrap_or(u32::MAX);
                render_one(engine.as_ref(), listener.as_ref(), &cancel, index, item).await
            }
        })
        .buffer_unordered(limit)
        .collect()
        .await;
    results.sort_by_key(|r| r.index);
    results
}

async fn render_one(
    engine: &dyn TtsEngine,
    listener: &dyn CoreEventListener,
    cancel: &CancelToken,
    index: u32,
    item: RenderItem,
) -> RenderResult {
    if cancel.is_cancelled() {
        return finish(listener, index, Err(RenderError::Cancelled));
    }
    let req = TtsRequest {
        instruct: None,
        text: item.text,
        voice_id: item.voice_id,
        language: item.language,
        seed: item.seed,
    };
    let outcome = engine.synthesize(req).await.map_err(RenderError::from);
    finish(listener, index, outcome)
}

/// 推送这一句的事件并生成结果。
fn finish(
    listener: &dyn CoreEventListener,
    index: u32,
    outcome: Result<TtsAudio, RenderError>,
) -> RenderResult {
    let event = match &outcome {
        Ok(audio) => CoreEvent::SegmentDone {
            index,
            duration_ms: audio.duration_ms(),
        },
        Err(RenderError::Cancelled) => CoreEvent::SegmentCancelled { index },
        Err(RenderError::Unavailable { message } | RenderError::Failed { message }) => {
            CoreEvent::SegmentFailed {
                index,
                message: message.clone(),
            }
        }
    };
    listener.on_event(event);
    match outcome {
        Ok(audio) => RenderResult {
            index,
            audio: Some(audio),
            error: None,
        },
        Err(e) => RenderResult {
            index,
            audio: None,
            error: Some(e),
        },
    }
}
