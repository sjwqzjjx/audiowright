// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 响度预设（M2 §11-3）：标准（M1 原样）、ACX、播客。
//!
//! 每档给出一份 [`MasterSpec`]：整章用什么测量值（积分响度或 RMS）、拉到多少、增益上限、
//! 限幅上限、是否按真峰值限幅。章增益在开流时由测量值和预设算出；缓存的测量值
//! （[`ChapterLevels`]）与预设无关，所以换预设不会用到旧结果。

use crate::master::{CHAPTER_GAIN_LIMIT_DB, CHAPTER_TARGET_LUFS};
use crate::out_meter::OutputStats;

/// ACX：整章 RMS 目标与允许范围（dBFS）。
pub const ACX_TARGET_RMS_DB: f64 = -20.0;
pub const ACX_RMS_MIN_DB: f64 = -23.0;
pub const ACX_RMS_MAX_DB: f64 = -18.0;
/// ACX：采样峰值上限。
pub const ACX_PEAK_DBFS: f64 = -3.0;
/// ACX：底噪上限（只检测、给警告，不做降噪）。
pub const ACX_NOISE_FLOOR_MAX_DB: f64 = -60.0;
/// 播客：积分响度目标与真峰值上限。
pub const PODCAST_TARGET_LUFS: f64 = -16.0;
pub const PODCAST_TRUE_PEAK_DBTP: f64 = -1.0;
/// 标准：采样峰值上限（与 [`crate::LIMITER_CEILING_DBFS`] 相同）。
const STANDARD_PEAK_DBFS: f64 = -3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum LoudnessPreset {
    /// -18 LUFS、采样峰值 -3 dBFS（M1 现状，默认）。
    #[default]
    Standard,
    /// RMS -23～-18 dB（目标 -20）、采样峰值 ≤ -3 dBFS、底噪 ≤ -60 dB（只检测）。
    Acx,
    /// -16 LUFS、真峰值 -1 dBTP。
    Podcast,
}

/// 整章拿什么来算增益。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelMeasure {
    IntegratedLufs,
    Rms,
}

/// 一章母带前的测量值（第一遍一次测出，所有预设通用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChapterLevels {
    /// 积分响度（LUFS），整章静音时为负无穷。
    pub lufs: f64,
    /// 整章 RMS（dBFS，含停顿），整章静音时为负无穷。
    pub rms_db: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasterSpec {
    pub measure: LevelMeasure,
    pub target_db: f64,
    pub gain_limit_db: f64,
    pub ceiling_db: f64,
    pub true_peak: bool,
}

impl MasterSpec {
    /// 把峰值上限再压低 `db`（给有损编码留余量；负数当 0）。
    pub fn with_headroom(self, db: f64) -> Self {
        Self {
            ceiling_db: self.ceiling_db - db.max(0.0),
            ..self
        }
    }

    /// 章增益（dB）：目标减测量值，夹在 ±上限；测不出（静音）时为 0。
    pub fn gain_db(&self, levels: ChapterLevels) -> f64 {
        let measured = match self.measure {
            LevelMeasure::IntegratedLufs => levels.lufs,
            LevelMeasure::Rms => levels.rms_db,
        };
        if !measured.is_finite() {
            return 0.0;
        }
        (self.target_db - measured).clamp(-self.gain_limit_db, self.gain_limit_db)
    }
}

fn fmt_db(v: f64) -> String {
    format!("{v:.1}")
}

impl LoudnessPreset {
    pub fn spec(self) -> MasterSpec {
        match self {
            Self::Standard => MasterSpec {
                measure: LevelMeasure::IntegratedLufs,
                target_db: CHAPTER_TARGET_LUFS,
                gain_limit_db: CHAPTER_GAIN_LIMIT_DB,
                ceiling_db: STANDARD_PEAK_DBFS,
                true_peak: false,
            },
            Self::Acx => MasterSpec {
                measure: LevelMeasure::Rms,
                target_db: ACX_TARGET_RMS_DB,
                gain_limit_db: CHAPTER_GAIN_LIMIT_DB,
                ceiling_db: ACX_PEAK_DBFS,
                true_peak: false,
            },
            Self::Podcast => MasterSpec {
                measure: LevelMeasure::IntegratedLufs,
                target_db: PODCAST_TARGET_LUFS,
                gain_limit_db: CHAPTER_GAIN_LIMIT_DB,
                ceiling_db: PODCAST_TRUE_PEAK_DBTP,
                true_peak: true,
            },
        }
    }

    /// 按预设要求核对一章的输出统计，返回不满足的项（中文，空表示都满足）。
    /// 标准和播客的响度、峰值由母带保证，这里只核对 ACX 的 RMS 范围、峰值和底噪。
    pub fn check(self, stats: &OutputStats) -> Vec<String> {
        if self != Self::Acx || stats.samples == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        if stats.rms_db.is_finite() && !(ACX_RMS_MIN_DB..=ACX_RMS_MAX_DB).contains(&stats.rms_db) {
            out.push(format!(
                "ACX：RMS {} dB，不在 -23～-18 dB 范围内",
                fmt_db(stats.rms_db)
            ));
        }
        if stats.peak_dbfs > ACX_PEAK_DBFS + 0.01 {
            out.push(format!(
                "ACX：峰值 {} dBFS，高于 -3 dBFS",
                fmt_db(stats.peak_dbfs)
            ));
        }
        if let Some(floor) = stats.noise_floor_db
            && floor > ACX_NOISE_FLOOR_MAX_DB
        {
            out.push(format!(
                "ACX：底噪约 {} dB，高于 -60 dB 的要求（本程序不做降噪，请检查声音或改用别的声音）",
                fmt_db(floor)
            ));
        }
        out
    }
}
