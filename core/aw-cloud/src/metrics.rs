// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 只记录数值。按 future 隔离，避免不同项目或并行批次读取全局计数差值。

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::JsonMode;

/// HTTP 计量包含重试和降级。用量只加总服务实际报告的字段，缺失时不推算。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LlmMetrics {
    pub logical_calls: u64,
    pub http_requests: u64,
    /// 每次实际提交给 HTTP 客户端的 JSON 正文字数（Unicode 标量）。
    pub request_chars: u64,
    pub http_ms: u64,
    pub retries: u64,
    pub retry_wait_ms: u64,
    pub mode_downgrades: u64,
    pub effort_downgrades: u64,
    pub last_mode: Option<JsonMode>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    /// 没有报告任何有效用量的 HTTP 尝试数，包含断线和错误响应。
    pub usage_missing: u64,
}

impl LlmMetrics {
    /// 合并已完成的调用。单个字段全部缺失时仍为 None。
    pub fn merge(&mut self, other: Self) {
        self.logical_calls += other.logical_calls;
        self.http_requests += other.http_requests;
        self.request_chars += other.request_chars;
        self.http_ms += other.http_ms;
        self.retries += other.retries;
        self.retry_wait_ms += other.retry_wait_ms;
        self.mode_downgrades += other.mode_downgrades;
        self.effort_downgrades += other.effort_downgrades;
        self.last_mode = other.last_mode.or(self.last_mode);
        self.usage_missing += other.usage_missing;
        for (field, value) in [
            (&mut self.prompt_tokens, other.prompt_tokens),
            (&mut self.completion_tokens, other.completion_tokens),
            (&mut self.total_tokens, other.total_tokens),
        ] {
            if let Some(n) = value {
                *field = Some(field.unwrap_or(0).saturating_add(n));
            }
        }
    }
}

tokio::task_local! {
    static CURRENT: Arc<Mutex<LlmMetrics>>;
}

/// 包裹一次或多次 complete_json（包括经过 FFI 的转发）。外部替身未提供 HTTP 观测时计数为零。
pub async fn measure_llm<F: Future>(call: F) -> (F::Output, LlmMetrics) {
    let stats = Arc::new(Mutex::new(LlmMetrics::default()));
    let result = CURRENT.scope(stats.clone(), call).await;
    let snapshot = *stats.lock().unwrap_or_else(|e| e.into_inner());
    // 批次外层和 FFI 内层可各自观测，内层完成后只向直接父级合并一次。
    Meter::current().update(|parent| parent.merge(snapshot));
    (result, snapshot)
}

/// 在切换到云端运行时之前捕获调用方的计量范围。
pub(crate) struct Meter(Option<Arc<Mutex<LlmMetrics>>>);

impl Meter {
    pub fn current() -> Self {
        Self(CURRENT.try_with(Arc::clone).ok())
    }

    pub fn update(&self, f: impl FnOnce(&mut LlmMetrics)) {
        if let Some(stats) = &self.0 {
            f(&mut stats.lock().unwrap_or_else(|e| e.into_inner()));
        }
    }

    pub fn response(&self, elapsed: Duration, text: Option<&str>) {
        if self.0.is_none() {
            return;
        }
        // 截断或输出结构错误也可能已经收费，在校验模型输出之前计入。
        #[derive(serde::Deserialize)]
        struct Envelope {
            usage: serde_json::Value,
        }
        let usage = text
            .and_then(|s| serde_json::from_str::<Envelope>(s).ok())
            .map(|v| v.usage)
            .unwrap_or_default();
        self.update(|m| {
            m.http_ms += elapsed.as_millis() as u64;
            let mut missing = true;
            for (name, field) in [
                ("prompt_tokens", &mut m.prompt_tokens),
                ("completion_tokens", &mut m.completion_tokens),
                ("total_tokens", &mut m.total_tokens),
            ] {
                if let Some(n) = usage[name].as_u64() {
                    *field = Some(field.unwrap_or(0).saturating_add(n));
                    missing = false;
                }
            }
            m.usage_missing -= u64::from(!missing);
        });
    }
}
