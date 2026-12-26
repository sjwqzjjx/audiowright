// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端引擎：LLM 接口（选角用，OpenAI 兼容客户端实现，测试可换假的）、钥匙串接口、OpenAI 兼容客户端、
//! 火山引擎（豆包语音合成）TTS 客户端。

mod llm;
mod metrics;
mod openai;
mod runtime;
mod volc;

pub use llm::{LlmEngine, LlmError, LlmJsonRequest, MAX_PARALLEL, SecretStore, StaticSecrets};
pub use metrics::{LlmMetrics, measure_llm};
pub use openai::{JsonMode, OpenAiCompatEngine, OpenAiConfig, TRUNCATED_MESSAGE, extract_json};
pub use volc::{
    VOLC_MAX_TEXT_BYTES, VOLC_SAMPLE_RATE, VolcAudio, VolcConfig, VolcError, VolcMetrics,
    VolcRequest, VolcTts, volc_emotion, volc_emotion_scale,
};

/// 兼容秒数形式。日期形式或溢出值无法安全缩短，交给上层暂停。
fn retry_after(resp: &reqwest::Response) -> Option<std::time::Duration> {
    let raw = resp.headers().get(reqwest::header::RETRY_AFTER)?;
    let value = raw.to_str().ok()?.trim();
    if !value.is_empty() && (value.bytes().all(|b| b.is_ascii_digit()) || value.ends_with("GMT")) {
        Some(std::time::Duration::from_secs(
            value.parse().unwrap_or(u64::MAX),
        ))
    } else {
        None
    }
}
