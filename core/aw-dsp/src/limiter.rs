// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 前瞻峰值限幅器（单声道）。
//!
//! 设 L = 前瞻样本数：
//! - `req[t] = min(1, 上限 / |x[t]|)`：让这个样本不超上限所需的增益；
//! - `e[t] = min(req[t..=t+L])`：往后看 L 个样本的最小需求；
//! - `avg[t] = mean(e[t-L..=t])`：再往回平均 L+1 个，得到平滑的增益曲线。
//!   `e[t-L..=t]` 每一个都 ≤ `req[t]`，所以 `avg[t] ≤ req[t]`，峰值有保证；
//! - 释放：增益每样本最多回升 `1 / 释放样本数`，避免压完立刻弹回。
//!
//! 输出比输入晚 L 个样本，`flush` 补齐，总长度和输入一致。
//!
//! 真峰值模式：req 按 4 倍过采样估出的局部真峰值算（见 [`TruePeakEstimator`]），
//! 再多 8 个样本的延迟；采样峰值模式（默认）与 M1 逐位相同。

use std::collections::VecDeque;

use crate::trim::ms_to_samples;
use crate::truepeak::TruePeakEstimator;

pub const LIMITER_CEILING_DBFS: f64 = -3.0;
pub const LIMITER_LOOKAHEAD_MS: u32 = 5;
const LIMITER_RELEASE_MS: u32 = 50;
/// 留一点余量吸收 f32 乘法的舍入误差。
const CEILING_SAFETY: f64 = 0.9999;
/// 真峰值模式再留 0.1 dB：增益逐样本变化、插值只有 4 倍，估算会略低于实际。
const TRUE_PEAK_SAFETY: f64 = 0.988_553_1;

pub struct Limiter {
    lookahead: usize,
    ceiling: f32,
    release_step: f32,
    /// 还没输出的输入样本（最多 L 个）及其 req。
    delay: VecDeque<(f32, f32)>,
    /// 真峰值模式的估算器；采样峰值模式为 None。
    true_peak: Option<TruePeakEstimator>,
    /// 单调递增队列：(样本序号, req)，用来求窗口最小值。
    min_window: VecDeque<(u64, f32)>,
    /// 最近 L+1 个 e 值及其和。
    recent_e: VecDeque<f32>,
    e_sum: f64,
    /// 已送入的样本数（含 flush 时补的虚拟样本）。
    fed: u64,
    gain: f32,
}

impl Limiter {
    /// M1 的限幅器：采样峰值上限 -3 dBFS。
    pub fn new(sample_rate: u32) -> Self {
        Self::with_ceiling(sample_rate, LIMITER_CEILING_DBFS, false)
    }

    /// 指定上限（dBFS 或 dBTP）；`true_peak` 为真时按过采样估出的真峰值限幅。
    pub fn with_ceiling(sample_rate: u32, ceiling_db: f64, true_peak: bool) -> Self {
        let lookahead = ms_to_samples(LIMITER_LOOKAHEAD_MS, sample_rate).max(1);
        let safety = if true_peak {
            CEILING_SAFETY * TRUE_PEAK_SAFETY
        } else {
            CEILING_SAFETY
        };
        let ceiling = (10f64.powf(ceiling_db / 20.0) * safety) as f32;
        let release = ms_to_samples(LIMITER_RELEASE_MS, sample_rate).max(1);
        Self {
            lookahead,
            ceiling,
            release_step: 1.0 / release as f32,
            delay: VecDeque::with_capacity(lookahead + 1),
            true_peak: true_peak.then(TruePeakEstimator::new),
            min_window: VecDeque::new(),
            recent_e: std::iter::repeat_n(1.0, lookahead + 1).collect(),
            e_sum: (lookahead + 1) as f64,
            fed: 0,
            gain: 1.0,
        }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(input.len());
        for &x in input {
            // 第二道防线：读样本时已经清洗过，这里再挡一次，保证输出全是有限值
            let x = if x.is_finite() { x } else { 0.0 };
            match self.true_peak.as_mut().map(|tp| tp.push(x)) {
                None => self.push_sample(x, x.abs(), &mut out),
                Some(Some((s, peak))) => self.push_sample(s, peak, &mut out),
                Some(None) => {}
            }
        }
        out
    }

    fn push_sample(&mut self, x: f32, peak: f32, out: &mut Vec<f32>) {
        let req = self.required_gain(peak);
        self.delay.push_back((x, req));
        self.push_req(req, out);
    }

    /// 冲出延迟线里剩下的样本。
    pub fn flush(&mut self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.delay.len());
        if let Some(tp) = self.true_peak.as_mut() {
            for (s, peak) in tp.flush() {
                self.push_sample(s, peak, &mut out);
            }
        }
        while !self.delay.is_empty() {
            self.push_req(1.0, &mut out);
        }
        out
    }

    fn push_req(&mut self, req: f32, out: &mut Vec<f32>) {
        let t = self.fed;
        self.fed += 1;
        while self.min_window.back().is_some_and(|&(_, r)| r >= req) {
            self.min_window.pop_back();
        }
        self.min_window.push_back((t, req));
        let Some(oldest) = t.checked_sub(self.lookahead as u64) else {
            return;
        };
        while self.min_window.front().is_some_and(|&(i, _)| i < oldest) {
            self.min_window.pop_front();
        }
        let e = self.min_window.front().map_or(1.0, |&(_, r)| r);
        self.e_sum += f64::from(e) - f64::from(self.recent_e.pop_front().unwrap_or(1.0));
        self.recent_e.push_back(e);
        let avg = (self.e_sum / self.recent_e.len() as f64).min(1.0) as f32;
        self.gain = avg.min(self.gain + self.release_step);
        if let Some((x, req_x)) = self.delay.pop_front() {
            // 数学上 avg ≤ 这个样本的 req；再和它取小，挡住浮点累加的误差
            let g = self.gain.min(req_x);
            out.push(x * g);
        }
    }

    fn required_gain(&self, peak: f32) -> f32 {
        if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        }
    }
}

/// 左右声道分别过采样，取较大的真峰值控制同一个前瞻包络，保持声像。
pub struct StereoLimiter {
    peaks: [TruePeakEstimator; 2],
    envelope: Limiter,
    frames: VecDeque<[f32; 2]>,
}

impl StereoLimiter {
    pub fn new(rate: u32, ceiling_db: f64) -> Self {
        let mut envelope = Limiter::with_ceiling(rate, ceiling_db, false);
        envelope.ceiling *= TRUE_PEAK_SAFETY as f32;
        Self {
            peaks: Default::default(),
            envelope,
            frames: VecDeque::new(),
        }
    }

    pub fn process(&mut self, pcm: &[f32]) -> Result<Vec<f32>, crate::DspError> {
        if !pcm.len().is_multiple_of(2) {
            return Err(crate::DspError::Loudness("立体声帧不完整".into()));
        }
        let mut gains = Vec::with_capacity(pcm.len() / 2);
        for frame in pcm.chunks_exact(2) {
            let clean = |x: f32| if x.is_finite() { x } else { 0. };
            let [left, right] = &mut self.peaks;
            if let (Some(l), Some(r)) = (left.push(clean(frame[0])), right.push(clean(frame[1]))) {
                self.push(l, r, &mut gains);
            }
        }
        Ok(self.apply(gains))
    }

    fn push(&mut self, left: (f32, f32), right: (f32, f32), gains: &mut Vec<f32>) {
        self.frames.push_back([left.0, right.0]);
        // 给单声道内核喂单位样本，延迟线输出的就是该帧的增益。
        self.envelope.push_sample(1.0, left.1.max(right.1), gains);
    }

    fn apply(&mut self, gains: Vec<f32>) -> Vec<f32> {
        self.frames
            .drain(..gains.len())
            .zip(gains)
            .flat_map(|([l, r], g)| [l * g, r * g])
            .collect()
    }

    pub fn flush(&mut self) -> Vec<f32> {
        let mut gains = Vec::new();
        let [left, right] = &mut self.peaks;
        for (l, r) in left.flush().into_iter().zip(right.flush()) {
            self.push(l, r, &mut gains);
        }
        gains.extend(self.envelope.flush());
        self.apply(gains)
    }
}
