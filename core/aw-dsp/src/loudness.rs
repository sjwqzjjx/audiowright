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

/// 以交错帧测总线。LUFS 合计各声道加权功率，RMS 按所有样本平均。
/// 因此居中的单声道内容放进双声道后，LUFS 读数比单声道高 3.01 dB，RMS 不变。
pub struct BusMeter {
    meter: EbuR128,
    channels: u32,
    power: f64,
    samples: u64,
}

impl BusMeter {
    pub fn new(rate: u32, channels: u32) -> Result<Self, DspError> {
        Self::with_mode(rate, channels, Mode::I | Mode::TRUE_PEAK)
    }

    /// 只测响度和 RMS，省去真峰值的过采样（耗时的大头），读数与 [`Self::new`] 相同。
    pub fn levels_only(rate: u32, channels: u32) -> Result<Self, DspError> {
        Self::with_mode(rate, channels, Mode::I)
    }

    fn with_mode(rate: u32, channels: u32, mode: Mode) -> Result<Self, DspError> {
        if !(1..=2).contains(&channels) {
            return Err(DspError::Loudness("仅支持单声道或立体声".into()));
        }
        Ok(Self {
            meter: EbuR128::new(channels, rate, mode).map_err(loudness_err)?,
            channels,
            power: 0.0,
            samples: 0,
        })
    }

    pub fn feed(&mut self, pcm: &[f32]) -> Result<(), DspError> {
        if !pcm.len().is_multiple_of(self.channels as usize) || !pcm.iter().all(|s| s.is_finite()) {
            return Err(DspError::Loudness("交错音频缺帧或包含无效样本".into()));
        }
        self.meter.add_frames_f32(pcm).map_err(loudness_err)?;
        self.samples += pcm.len() as u64;
        self.power += pcm.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        Ok(())
    }

    pub fn levels(&self) -> Result<crate::ChapterLevels, DspError> {
        Ok(crate::ChapterLevels {
            lufs: self.meter.loudness_global().map_err(loudness_err)?,
            rms_db: 10.0 * (self.power / self.samples.max(1) as f64).log10(),
        })
    }

    pub fn true_peak_db(&self) -> Result<f64, DspError> {
        let mut peak = 0.0f64;
        for ch in 0..self.channels {
            peak = peak.max(self.meter.true_peak(ch).map_err(loudness_err)?);
        }
        Ok(20.0 * peak.log10())
    }
}
