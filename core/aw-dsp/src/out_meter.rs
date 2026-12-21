// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 母带后输出的统计：整体 RMS、采样峰值、底噪估计。流式喂入，内存不随时长增长。
//!
//! 底噪：50 ms 不重叠窗口的 RMS 取最低值；超过 5% 样本恰为 0 的窗口（句间插入的数字静音及其
//! 边上的窗口）不算。我们把句首尾静音裁掉换成了数字静音，真正的底噪只留在句内的字词间隙里，
//! 短窗口才能落进这些间隙。这是估计值，只用来给警告。

/// 底噪窗口长度。
pub const NOISE_WINDOW_MS: u32 = 50;
/// 零样本超过窗口的 1/20（5%）就不算：跨在数字静音边上的窗口会把底噪稀释得偏低。
/// 留 5% 而不是 0，是因为 16 位缓存里很安静的地方本来就会有个别恰为 0 的样本。
const ZERO_SHARE_DENOM: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputStats {
    pub samples: u64,
    /// 整体 RMS（dBFS，含停顿）；没有样本或全静音时为负无穷。
    pub rms_db: f64,
    /// 采样峰值（dBFS）。
    pub peak_dbfs: f64,
    /// 底噪估计（dB）；没有可用窗口时为 None。
    pub noise_floor_db: Option<f64>,
}

pub struct OutputMeter {
    window: usize,
    sum_sq: f64,
    count: u64,
    peak: f32,
    win_sum: f64,
    win_len: usize,
    win_zeros: usize,
    floor_ms: Option<f64>,
}

fn to_db(power: f64) -> f64 {
    10.0 * power.log10()
}

impl OutputMeter {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            window: crate::trim::ms_to_samples(NOISE_WINDOW_MS, sample_rate).max(1),
            sum_sq: 0.0,
            count: 0,
            peak: 0.0,
            win_sum: 0.0,
            win_len: 0,
            win_zeros: 0,
            floor_ms: None,
        }
    }

    pub fn feed(&mut self, block: &[f32]) {
        for &v in block {
            let sq = f64::from(v) * f64::from(v);
            self.sum_sq += sq;
            self.count += 1;
            self.peak = self.peak.max(v.abs());
            self.win_sum += sq;
            self.win_len += 1;
            if v == 0.0 {
                self.win_zeros += 1;
            }
            if self.win_len == self.window {
                self.close_window();
            }
        }
    }

    fn close_window(&mut self) {
        if self.win_zeros * ZERO_SHARE_DENOM <= self.win_len {
            let ms = self.win_sum / self.win_len as f64;
            self.floor_ms = Some(self.floor_ms.map_or(ms, |f| f.min(ms)));
        }
        self.win_sum = 0.0;
        self.win_len = 0;
        self.win_zeros = 0;
    }

    pub fn stats(&self) -> OutputStats {
        let rms_db = if self.count == 0 {
            f64::NEG_INFINITY
        } else {
            to_db(self.sum_sq / self.count as f64)
        };
        OutputStats {
            samples: self.count,
            rms_db,
            peak_dbfs: 20.0 * f64::from(self.peak).log10(),
            noise_floor_db: self.floor_ms.map(to_db),
        }
    }
}
