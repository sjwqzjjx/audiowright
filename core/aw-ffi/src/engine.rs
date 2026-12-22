// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 推理引擎接口：由 Swift（XPC 推理服务）或云端 adapter 实现，Rust 只通过 trait 调用。

#[derive(Clone, uniffi::Record)]
pub struct TtsRequest {
    pub text: String,
    pub voice_id: String,
    pub language: String,
    pub seed: u64,
    /// Qwen3-TTS CustomVoice 的情绪指令（设计 §4，由情绪与强度档位决定）；nil 表示平静、不传。
    #[uniffi(default = None)]
    pub instruct: Option<String>,
}

impl std::fmt::Debug for TtsRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtsRequest")
            .field("text_chars", &self.text.chars().count())
            .finish_non_exhaustive()
    }
}

/// 单声道 PCM 音频。采样用小端 Float32 字节传递：UniFFI 对 `Vec<f32>` 逐元素序列化，
/// 60 秒音频往返要 200 ms 以上；`Vec<u8>` 在 Swift 侧是 `Data`，整块拷贝。
#[derive(Clone, PartialEq, uniffi::Record)]
pub struct TtsAudio {
    pub sample_rate: u32,
    pub model_id: String,
    pub pcm_f32le: Vec<u8>,
}

const BYTES_PER_SAMPLE: usize = 4;

/// 只输出采样率、模型 id 和字节数，避免日志和断言失败时打印几 MB 的音频。
impl std::fmt::Debug for TtsAudio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtsAudio")
            .field("sample_rate", &self.sample_rate)
            .field("model_id", &self.model_id)
            .field("pcm_bytes", &self.pcm_f32le.len())
            .finish()
    }
}

impl TtsAudio {
    /// 从 Float32 采样构造（转成小端字节）。
    pub fn from_samples(sample_rate: u32, model_id: impl Into<String>, samples: &[f32]) -> Self {
        let mut pcm_f32le = Vec::with_capacity(samples.len() * BYTES_PER_SAMPLE);
        samples
            .iter()
            .for_each(|s| pcm_f32le.extend_from_slice(&s.to_le_bytes()));
        Self {
            sample_rate,
            model_id: model_id.into(),
            pcm_f32le,
        }
    }

    /// 完整采样的个数；末尾不足 4 字节的部分忽略。
    pub fn sample_count(&self) -> usize {
        self.pcm_f32le.len() / BYTES_PER_SAMPLE
    }

    /// 解码成 Float32 采样。
    pub fn samples(&self) -> Vec<f32> {
        self.pcm_f32le
            .chunks_exact(BYTES_PER_SAMPLE)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    }

    /// 音频时长（毫秒，向下取整）。采样率为 0 时返回 0。
    pub fn duration_ms(&self) -> u32 {
        if self.sample_rate == 0 {
            return 0;
        }
        let ms = self.sample_count() as u64 * 1000 / u64::from(self.sample_rate);
        u32::try_from(ms).unwrap_or(u32::MAX)
    }
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum EngineError {
    #[error("引擎不可用：{message}")]
    Unavailable { message: String },
    #[error("合成失败：{message}")]
    Failed { message: String },
    #[error("已取消")]
    Cancelled,
    /// 合成超时（推理服务已回收进程并在新进程里重试过一次）：渲染器直接标失败，不再重试。
    #[error("{message}")]
    TimedOut { message: String },
}

/// 外部实现抛出了 UniFFI 无法识别的错误（例如 Swift 端抛出了别的 Error 类型）。
impl From<uniffi::UnexpectedUniFFICallbackError> for EngineError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: "推理回调返回了无法识别的错误".into(),
        }
    }
}

#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait TtsEngine: Send + Sync {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError>;
}
