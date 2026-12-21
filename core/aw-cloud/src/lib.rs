// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端引擎：LLM 接口（选角用，OpenAI 兼容客户端实现，测试可换假的）、钥匙串接口、OpenAI 兼容客户端、
//! 火山引擎（豆包语音合成）TTS 客户端。

mod llm;
mod openai;
mod runtime;
mod volc;

pub use llm::{LlmEngine, LlmError, LlmJsonRequest, SecretStore, StaticSecrets};
pub use openai::{JsonMode, OpenAiCompatEngine, OpenAiConfig, TRUNCATED_MESSAGE, extract_json};
pub use volc::{
    VOLC_MAX_TEXT_BYTES, VOLC_SAMPLE_RATE, VolcAudio, VolcConfig, VolcError, VolcRequest, VolcTts,
    volc_emotion, volc_emotion_scale,
};
