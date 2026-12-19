// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 句级响度：每句测积分响度（EBU R128 模式 I），拉到 -20 LUFS，增益夹在 ±12 dB。

use ebur128::{EbuR128, Mode};

use crate::DspError;

pub const SEGMENT_TARGET_LUFS: f64 = -20.0;
pub const SEGMENT_GAIN_LIMIT_DB: f64 = 12.0;
/// 比这短的句子不测响度（R128 的门限块就是 400 ms），用同章中位数增益。
pub const MIN_MEASURE_MS: u32 = 400;

pub(crate) fn loudness_err(e: ebur128::Error) -> DspError {
    DspError::Loudness(format!("{e:?}"))
}

/// 单声道响度计。
pub(crate) fn meter(sample_rate: u32) -> Result<EbuR128, DspError> {
    EbuR128::new(1, sample_rate, Mode::I).map_err(loudness_err)
}

/// 一段样本的积分响度（LUFS）；全是静音时为负无穷。
pub fn measure_lufs(samples: &[f32], sample_rate: u32) -> Result<f64, DspError> {
    let mut m = meter(sample_rate)?;
    m.add_frames_f32(samples).map_err(loudness_err)?;
    m.loudness_global().map_err(loudness_err)
}

/// 句增益（dB）：目标减实测，夹在 ±12 dB。测不出（负无穷）时按最大提升。
pub fn segment_gain_db(measured_lufs: f64) -> f64 {
    if measured_lufs.is_nan() {
        return 0.0;
    }
    (SEGMENT_TARGET_LUFS - measured_lufs).clamp(-SEGMENT_GAIN_LIMIT_DB, SEGMENT_GAIN_LIMIT_DB)
}

/// 中位数；没有可测的句子时取 0 dB。
pub fn median_gain_db(gains: &[f64]) -> f64 {
    if gains.is_empty() {
        return 0.0;
    }
    let mut sorted = gains.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

pub(crate) fn db_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}
