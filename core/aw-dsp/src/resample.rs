// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 线性插值重采样。只在同章出现不同采样率时用（M1 实际不会触发）。

/// 输出长度 = round(输入长度 × to / from)；超出末尾的位置取最后一个样本。
pub fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let out_len = (input.len() as u64 * u64::from(to) + u64::from(from) / 2) / u64::from(from);
    let step = f64::from(from) / f64::from(to);
    let last = input.len() - 1;
    (0..out_len)
        .map(|j| {
            let pos = j as f64 * step;
            let i = (pos.floor() as usize).min(last);
            let frac = (pos - i as f64) as f32;
            let a = input[i];
            let b = input[(i + 1).min(last)];
            a + (b - a) * frac
        })
        .collect()
}
