// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染器看到的推理引擎。`aw-ffi` 把 Swift 的 `TtsEngine` 适配成它，测试里用假引擎。

/// 一句的合成请求。`language` 是推理服务的语言名（如 "chinese"）。
/// 情绪只给角色台词（旁白固定平静）：`emotion` / `intensity` 给云端引擎映射成服务商参数，
/// `instruct` 是同一情绪在 Qwen3-TTS CustomVoice 下的指令文本（neutral 为 None）。
#[derive(Debug, Clone, PartialEq)]
pub struct SynthRequest {
    pub text: String,
    pub voice_id: String,
    pub language: String,
    pub seed: u64,
    pub instruct: Option<String>,
    pub emotion: Option<aw_project::Emotion>,
    /// 情绪强度 0–1（没有情绪时无意义）。
    pub intensity: f32,
}

/// 单声道小端 Float32 PCM。渲染器拿到后立即写进缓存并释放。
#[derive(Clone, PartialEq)]
pub struct SynthAudio {
    pub sample_rate: u32,
    pub model_id: String,
    pub pcm_f32le: Vec<u8>,
}

impl std::fmt::Debug for SynthAudio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SynthAudio")
            .field("sample_rate", &self.sample_rate)
            .field("model_id", &self.model_id)
            .field("pcm_bytes", &self.pcm_f32le.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SynthError {
    /// 服务不可用、模型找不到等：不计失败次数，暂停整个循环等 `resume`。
    #[error("引擎不可用：{0}")]
    Unavailable(String),
    /// 这一句合成失败：计一次失败，最多重试 2 次。
    #[error("合成失败：{0}")]
    Failed(String),
    /// 引擎自己取消了请求（不是渲染器取消的）：按一次失败计。
    #[error("引擎取消了请求")]
    Cancelled,
}

/// 渲染器取消在飞请求的方式是丢弃这个 future；实现方应在 future 被丢弃时停止推理
/// （UniFFI 的外部 future 被丢弃时会取消 Swift 的 Task）。
#[async_trait::async_trait]
pub trait Synth: Send + Sync {
    async fn synthesize(&self, req: SynthRequest) -> Result<SynthAudio, SynthError>;

    /// 这次请求的“合成风格”，进缓存键：同风格同键。默认是 Qwen3-TTS 的指令文本；
    /// 云端引擎返回它实际发给服务商的情绪参数（声音不支持情绪时返回 None，免得改情绪白白重做付费）。
    fn style_key(&self, req: &SynthRequest) -> Option<String> {
        req.instruct.clone()
    }

    /// 这个声音能不能按情绪合成（设计 §11-8）。不能时渲染器不传情绪指令和情绪参数。
    fn supports_emotion(&self, _voice_id: &str) -> bool {
        true
    }
}
