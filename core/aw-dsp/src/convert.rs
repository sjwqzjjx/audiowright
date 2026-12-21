// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 换输出采样率的章流：只乘增益的母带流（章采样率）→ 带限 sinc 重采样 → 截到精确长度 →
//! 在输出采样率上按预设的上限做真峰值限幅（不论预设本身按采样峰值还是真峰值）。峰值要求因此在
//! 输出采样率上成立；标准预设在 24 kHz 不重采样时仍按采样峰值限（与 M1 逐位相同），不经过这里。

use std::collections::VecDeque;

use crate::DspError;
use crate::limiter::Limiter;
use crate::master::MasteredStream;
use crate::preset::MasterSpec;
use crate::sinc_resample::SincResampler;
use crate::source::SegmentSource;

/// 每次从母带流拉多少个章采样率样本。
const PULL: usize = 4096;

pub struct ConvertedStream<'a, S> {
    src: MasteredStream<'a, S>,
    resampler: SincResampler,
    limiter: Limiter,
    /// 重采样后要的样本数（限幅前后长度一致）。
    target: u64,
    /// 已交给限幅器的重采样样本数。
    fed: u64,
    src_done: bool,
    flushed: bool,
    ready: VecDeque<f32>,
}

impl<'a, S: SegmentSource> ConvertedStream<'a, S> {
    /// `gain_only` 应是去掉了限幅器的母带流（[`MasteredStream::without_limiter`]）；
    /// 输出正好 `target` 个 `out_rate` 样本，按 `spec` 的上限做真峰值限幅。
    pub fn new(
        gain_only: MasteredStream<'a, S>,
        out_rate: u32,
        target: u64,
        spec: MasterSpec,
    ) -> Result<Self, DspError> {
        let resampler = SincResampler::new(gain_only.sample_rate(), out_rate)?;
        Ok(Self {
            src: gain_only,
            resampler,
            limiter: Limiter::with_ceiling(out_rate, spec.ceiling_db, true),
            target,
            fed: 0,
            src_done: false,
            flushed: false,
            ready: VecDeque::new(),
        })
    }

    /// 拉最多 `max_samples` 个输出采样率的样本；章结束返回 `None`。
    pub fn next_block(&mut self, max_samples: usize) -> Result<Option<Vec<f32>>, DspError> {
        let max_samples = max_samples.max(1);
        while self.ready.len() < max_samples && !self.flushed {
            if self.fed >= self.target {
                self.ready.extend(self.limiter.flush());
                self.flushed = true;
                break;
            }
            let resampled = if self.src_done {
                self.resampler.flush()?
            } else {
                match self.src.next_block(PULL)? {
                    Some(block) => self.resampler.process(&block)?,
                    None => {
                        self.src_done = true;
                        continue;
                    }
                }
            };
            let room = (self.target - self.fed).min(resampled.len() as u64) as usize;
            self.fed += room as u64;
            self.ready.extend(self.limiter.process(&resampled[..room]));
        }
        let n = self.ready.len().min(max_samples);
        let out: Vec<f32> = self.ready.drain(..n).collect();
        Ok((n > 0).then_some(out))
    }
}
