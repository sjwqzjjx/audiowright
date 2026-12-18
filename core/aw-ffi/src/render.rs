// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 批量渲染：按并发上限调用 TtsEngine，结果按输入顺序返回。

use crate::engine::TtsAudio;

#[derive(Debug, Clone, uniffi::Record)]
pub struct RenderResult {
    pub index: u32,
    pub audio: Option<TtsAudio>,
    pub error: Option<String>,
}

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;

use crate::engine::{TtsEngine, TtsRequest};
use crate::events::{CoreEvent, CoreEventListener};

const CANCELLED: &str = "cancelled";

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

/// 按 `concurrency`（0 视为 1）并发合成 `texts`，结果按输入顺序返回。
/// 单句失败不影响其他句；每句结束时向 `listener` 推送一个事件。
/// 取消后尚未开始的句子不再调用引擎，结果标记为 "cancelled"（不推送事件）。
#[uniffi::export]
pub async fn render_batch(
    engine: Arc<dyn TtsEngine>,
    listener: Arc<dyn CoreEventListener>,
    texts: Vec<String>,
    concurrency: u32,
    cancel: Arc<CancelToken>,
) -> Vec<RenderResult> {
    let limit = usize::try_from(concurrency.max(1)).unwrap_or(1);
    let mut results: Vec<RenderResult> = futures::stream::iter(texts.into_iter().enumerate())
        .map(|(i, text)| {
            let engine = Arc::clone(&engine);
            let listener = Arc::clone(&listener);
            let cancel = Arc::clone(&cancel);
            async move {
                let index = u32::try_from(i).unwrap_or(u32::MAX);
                render_one(engine.as_ref(), listener.as_ref(), &cancel, index, text).await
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
    text: String,
) -> RenderResult {
    if cancel.is_cancelled() {
        return RenderResult {
            index,
            audio: None,
            error: Some(CANCELLED.to_owned()),
        };
    }
    let req = TtsRequest {
        text,
        voice_id: String::new(),
        seed: 0,
    };
    match engine.synthesize(req).await {
        Ok(audio) => {
            listener.on_event(CoreEvent::SegmentDone {
                index,
                duration_ms: audio.duration_ms(),
            });
            RenderResult {
                index,
                audio: Some(audio),
                error: None,
            }
        }
        Err(e) => {
            let message = e.to_string();
            listener.on_event(CoreEvent::SegmentFailed {
                index,
                message: message.clone(),
            });
            RenderResult {
                index,
                audio: None,
                error: Some(message),
            }
        }
    }
}
