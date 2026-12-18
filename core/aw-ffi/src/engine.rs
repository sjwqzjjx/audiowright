// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 推理引擎接口：由 Swift（XPC 推理服务）或云端 adapter 实现，Rust 只通过 trait 调用。

#[derive(Debug, Clone, uniffi::Record)]
pub struct TtsRequest {
    pub text: String,
    pub voice_id: String,
    pub seed: u64,
}

/// 单声道 PCM 音频。采样用小端 Float32 字节传递：UniFFI 对 `Vec<f32>` 逐元素序列化，
/// 60 秒音频往返要 200 ms 以上；`Vec<u8>` 在 Swift 侧是 `Data`，整块拷贝。
#[derive(Debug, Clone, uniffi::Record)]
pub struct TtsAudio {
    pub sample_rate: u32,
    pub pcm_f32le: Vec<u8>,
}

const BYTES_PER_SAMPLE: usize = 4;

impl TtsAudio {
    pub fn from_samples(sample_rate: u32, samples: &[f32]) -> Self {
        let pcm_f32le = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        Self {
            sample_rate,
            pcm_f32le,
        }
    }

    /// 完整采样的个数；末尾不足 4 字节的部分忽略。
    pub fn sample_count(&self) -> usize {
        self.pcm_f32le.len() / BYTES_PER_SAMPLE
    }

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
}

/// 外部实现抛出了 UniFFI 无法识别的错误（例如 Swift 端抛出了别的 Error 类型）。
impl From<uniffi::UnexpectedUniFFICallbackError> for EngineError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { message: e.reason }
    }
}

#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait TtsEngine: Send + Sync {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError>;
}
