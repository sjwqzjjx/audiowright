// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 带限 sinc 重采样（单声道、流式），给导出把章采样率（24 kHz）转成 44.1 / 48 kHz。
//!
//! 用 rubato 的异步 sinc 重采样器（320 点 Blackman-Harris² 窗、自动截止频率、1024 倍过采样表、三次插值；
//! 1 kHz 正弦逐点误差约 -78 dBFS）。320 是 160 的倍数，24→44.1 / 48 kHz 时滤波器延迟都是整数个输出样本。
//! 重采样器自带的延迟在开头裁掉，所以输出和输入在时间上对齐；`flush` 喂静音把尾巴冲出来，
//! 调用方按 [`resampled_len`] 截到精确长度。

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, WindowFunction};

use crate::DspError;

/// 每次喂给 rubato 的输入块大小（样本）。
const CHUNK: usize = 1024;

/// `src_samples` 个章采样率样本重采样到 `to` 后的样本数：四舍五入到最近的输出样本。
pub fn resampled_len(src_samples: u64, from: u32, to: u32) -> u64 {
    if from == to || from == 0 {
        return src_samples;
    }
    let (num, den) = (u128::from(src_samples) * u128::from(to), u128::from(from));
    ((num + den / 2) / den) as u64
}

/// 流式单声道 sinc 重采样器。
pub struct SincResampler {
    inner: Async<f32>,
    /// 还没凑够一块的输入。
    pending: Vec<f32>,
    /// 开头还要丢掉的延迟样本数。
    to_trim: usize,
    out_buf: Vec<f32>,
}

fn resample_error(e: impl std::fmt::Display) -> DspError {
    DspError::Resample(e.to_string())
}

impl SincResampler {
    pub fn new(from: u32, to: u32) -> Result<Self, DspError> {
        for rate in [from, to] {
            if rate == 0 {
                return Err(DspError::InvalidSampleRate(rate));
            }
        }
        let params = SincInterpolationParameters::new(320, WindowFunction::BlackmanHarris2)
            .oversampling_factor(1024);
        let ratio = f64::from(to) / f64::from(from);
        let inner = Async::<f32>::new_sinc(ratio, 1.0, &params, CHUNK, 1, FixedAsync::Input)
            .map_err(resample_error)?;
        // rubato 报的延迟比实际多 1 个输出样本（实测：裁掉 output_delay 后输出超前正好 1 个样本，
        // 44.1 / 48 kHz 都一样），少裁一个才和输入时间对齐；测试 `sinc_resampler_reproduces_a_sine_without_delay` 锁住
        let to_trim = inner.output_delay().saturating_sub(1);
        let out_buf = vec![0.0; inner.output_frames_max()];
        Ok(Self {
            inner,
            pending: Vec::with_capacity(CHUNK),
            to_trim,
            out_buf,
        })
    }

    /// 喂一块输入，返回已经算出来的输出（开头的延迟已裁掉，可能为空）。
    pub fn process(&mut self, input: &[f32]) -> Result<Vec<f32>, DspError> {
        let mut out = Vec::new();
        let mut rest = input;
        while !rest.is_empty() {
            let take = (CHUNK - self.pending.len()).min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() == CHUNK {
                let chunk = std::mem::replace(&mut self.pending, Vec::with_capacity(CHUNK));
                self.run(&chunk, None, &mut out)?;
            }
        }
        Ok(out)
    }

    /// 输入已结束：把剩下的输入和一块静音交给重采样器，返回冲出来的输出。可以反复调用，直到够长。
    pub fn flush(&mut self) -> Result<Vec<f32>, DspError> {
        let chunk = std::mem::take(&mut self.pending);
        let mut padded = chunk.clone();
        padded.resize(CHUNK, 0.0);
        let mut out = Vec::new();
        self.run(&padded, Some(chunk.len()), &mut out)?;
        Ok(out)
    }

    fn run(
        &mut self,
        chunk: &[f32],
        partial: Option<usize>,
        out: &mut Vec<f32>,
    ) -> Result<(), DspError> {
        let input = InterleavedSlice::new(chunk, 1, CHUNK).map_err(resample_error)?;
        let frames = self.out_buf.len();
        let mut output =
            InterleavedSlice::new_mut(&mut self.out_buf, 1, frames).map_err(resample_error)?;
        let indexing = partial.map(|n| Indexing::new().partial_len(n));
        let (_, produced) = self
            .inner
            .process_into_buffer(&input, &mut output, indexing.as_ref())
            .map_err(resample_error)?;
        let skip = self.to_trim.min(produced);
        self.to_trim -= skip;
        out.extend_from_slice(&self.out_buf[skip..produced]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 复审 M5：重采样器本身出错归为 `DspError::Resample`（不是响度测量失败）。
    #[test]
    fn resampler_errors_are_resample_errors() {
        let err = resample_error("比例无效");
        assert!(matches!(err, DspError::Resample(_)), "{err:?}");
        assert_eq!(err.to_string(), "重采样失败：比例无效");
    }
}
