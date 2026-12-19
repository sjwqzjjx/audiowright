// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 去首尾静音：20 ms 窗 RMS，低于 -45 dBFS 算静音，首尾各留 30 ms 余量。

use std::ops::Range;

pub const TRIM_WINDOW_MS: u32 = 20;
pub const TRIM_THRESHOLD_DBFS: f64 = -45.0;
pub const TRIM_MARGIN_MS: u32 = 30;

pub(crate) fn ms_to_samples(ms: u32, sample_rate: u32) -> usize {
    (u64::from(ms) * u64::from(sample_rate) / 1000) as usize
}

/// 返回保留的样本范围；整句都低于阈值时返回 `None`（空句）。
/// 窗不重叠，最后一个不完整的窗按实际长度算 RMS。
pub fn trim_range(samples: &[f32], sample_rate: u32) -> Option<Range<usize>> {
    let window = ms_to_samples(TRIM_WINDOW_MS, sample_rate).max(1);
    let margin = ms_to_samples(TRIM_MARGIN_MS, sample_rate);
    let threshold = 10f64.powf(TRIM_THRESHOLD_DBFS / 20.0);
    let loud = |chunk: &[f32]| {
        let sum: f64 = chunk.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
        (sum / chunk.len() as f64).sqrt() >= threshold
    };
    let mut windows = samples.chunks(window);
    let first = windows.clone().position(loud)?;
    let last = windows.rposition(loud)?;
    let start = (first * window).saturating_sub(margin);
    let end = ((last + 1) * window).min(samples.len());
    Some(start..(end + margin).min(samples.len()))
}
