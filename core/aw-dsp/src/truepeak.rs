// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 真峰值估算：4 倍过采样（Hann 窗 sinc 插值，每个插值点用前后各 8 个样本）。
//!
//! 每个样本的“局部真峰值”= max(|x[c]|, (c-1, c) 和 (c, c+1) 两个区间里 3 个插值点的绝对值)。
//! 需要往后看 8 个样本，所以输出比输入晚 8 个样本；`flush` 补零冲出，总数与输入一致。

use std::collections::VecDeque;

/// 每侧抽头数。
const HALF_TAPS: usize = 8;
/// 过采样倍数。
const OVERSAMPLE: usize = 4;
const PHASES: usize = OVERSAMPLE - 1;

pub struct TruePeakEstimator {
    /// 每个插值相位（1/4、2/4、3/4）的系数，对应 x[c-7..=c+8]。
    coefs: [[f32; 2 * HALF_TAPS]; PHASES],
    /// 最近 2N+1 个样本（开头用 N 个 0 代表起点之前）；中心是第 N 个。
    history: VecDeque<f32>,
    /// 上一个中心的 (c, c+1) 区间峰值，就是这一个中心的 (c-1, c)。
    prev_interval: f32,
    /// 已送入的真实样本数和已输出的样本数（flush 只补到两者相等）。
    fed: u64,
    emitted: u64,
}

fn coef(u: f64) -> f32 {
    let n = HALF_TAPS as f64;
    if u.abs() >= n {
        return 0.0;
    }
    let sinc = if u == 0.0 {
        1.0
    } else {
        (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u)
    };
    let window = 0.5 * (1.0 + (std::f64::consts::PI * u / n).cos());
    (sinc * window) as f32
}

impl Default for TruePeakEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeakEstimator {
    pub fn new() -> Self {
        let mut coefs = [[0f32; 2 * HALF_TAPS]; PHASES];
        for (p, row) in coefs.iter_mut().enumerate() {
            let f = (p + 1) as f64 / OVERSAMPLE as f64;
            for (j, c) in row.iter_mut().enumerate() {
                // j 对应偏移 k = j - (N - 1)，取值 -N+1..=N
                let k = j as f64 - (HALF_TAPS as f64 - 1.0);
                *c = coef(f - k);
            }
        }
        Self {
            coefs,
            history: std::iter::repeat_n(0.0, HALF_TAPS).collect(),
            prev_interval: 0.0,
            fed: 0,
            emitted: 0,
        }
    }

    /// 输出延迟（样本）。
    pub fn latency(&self) -> usize {
        HALF_TAPS
    }

    /// 送入一个样本；攒够前后文以后返回 (延迟后的样本, 它的局部真峰值)。
    pub fn push(&mut self, x: f32) -> Option<(f32, f32)> {
        self.fed += 1;
        self.push_inner(x)
    }

    /// 冲出剩下的样本。
    pub fn flush(&mut self) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        while self.emitted < self.fed {
            if let Some(v) = self.push_inner(0.0) {
                out.push(v);
            }
        }
        out
    }

    fn push_inner(&mut self, x: f32) -> Option<(f32, f32)> {
        self.history.push_back(x);
        if self.history.len() < 2 * HALF_TAPS + 1 {
            return None;
        }
        let center = self.history[HALF_TAPS];
        let next_interval = self.interval_peak();
        let tp = center.abs().max(self.prev_interval).max(next_interval);
        self.prev_interval = next_interval;
        self.history.pop_front();
        self.emitted += 1;
        Some((center, tp))
    }

    /// 中心样本 c 与 c+1 之间 3 个插值点的最大绝对值（用 x[c-7..=c+8]）。
    fn interval_peak(&self) -> f32 {
        let window = self.history.range(1..=2 * HALF_TAPS);
        let mut acc = [0f32; PHASES];
        for (j, &v) in window.enumerate() {
            for (a, row) in acc.iter_mut().zip(&self.coefs) {
                *a += v * row[j];
            }
        }
        acc.iter().fold(0f32, |m, v| m.max(v.abs()))
    }
}
