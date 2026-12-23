// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出的母带与码率策略：输出格式、编码余量、响度目标、低码率警告、文件大小预估。
//! 从 run.rs 拆出，纯搬移。

use super::api::{ExportError, TOO_LARGE_HINT};
use super::settings::LoudnessPreset;

/// 按码率预估文件大小时留的余量（AAC 实际码率会略有波动，另有容器开销）。
const SIZE_MARGIN: f64 = 1.05;

/// 输出格式：采样率、声道数、AAC 码率。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OutputFormat {
    pub sample_rate: u32,
    pub channels: u32,
    pub bitrate_kbps: u32,
}

/// 有损编码会把峰值抬高，母带时给 ACX / 播客的峰值上限再压低多少（dB）：按“每 kHz 采样率分到多少码率”
/// （kbps ÷ kHz）分档，每项是（该档上限，余量），从小到大取第一个不超过上限的档。
/// 低码率时编码器对噪声类内容（擦音）只保留能量、不保留波形，重建出的峰值和限幅前的波形无关，
/// 只能留经验余量。同样 64 kbps，48 kHz 比 24 kHz 差得多；立体声是双单声道，编码器按和差编码，
/// 几乎不额外占码率，所以不按声道分摊。
/// 界面开放的码率落在 1.33、2.0、2.67、2.90、3.33、3.63、4.0、4.35、5.33、5.80 这些点上；
/// 档的边界取在相邻实测点的中间（1.65、2.8、4.8），离每个实测点都有余地。
/// App 测试（AudioToolbox AAC-LC、尖峰和擦音很多的内容）实测编码后峰值比限幅上限最多高：
/// 1.33 约 3.0 dB，2.0 约 1.9 dB，2.67 约 0.9～1.7 dB，2.9～4.35 约 0.9 dB，5.3 以上约 0；余量再多留约 0.4 dB。
/// 注意：码率很低时编码后的峰值主要由信号能量和编码噪声决定，再压低上限几乎没用（实测 48 kHz 立体声
/// 64 kbps 的播客，上限从 -2 降到 -4.5 dBTP，编码后真峰值都是 -2.1），所以 44.1 / 48 kHz 下
/// ACX / 播客只开放 ≥ [`MIN_STRICT_BITRATE_ABOVE_NATIVE`] 的码率（见 [`min_strict_bitrate`]）。
const CODEC_HEADROOM: [(f64, f64); 4] = [(1.65, 3.5), (2.8, 2.5), (4.8, 1.3), (f64::INFINITY, 0.8)];

/// ACX / 播客的最低码率（kbps），更低时界面不开放，接口照常导出但给警告：
/// 44.1 / 48 kHz 下低于 128 kbps 时编码后的峰值压不住；24 kHz 立体声低于 64 kbps（每声道 24 kbps）时
/// 编码后响度掉约 1.5 LU（实测 48 kbps 播客 -16.0 → -17.5 LUFS）。24 kHz 单声道不限。
const MIN_STRICT_BITRATE_ABOVE_NATIVE: u32 = 128;
const MIN_STRICT_BITRATE_NATIVE_STEREO: u32 = 64;

fn min_strict_bitrate(fmt: OutputFormat) -> u32 {
    if fmt.sample_rate > aw_dsp::DEFAULT_SAMPLE_RATE {
        MIN_STRICT_BITRATE_ABOVE_NATIVE
    } else if fmt.channels > 1 {
        MIN_STRICT_BITRATE_NATIVE_STEREO
    } else {
        0
    }
}

fn codec_headroom_db(fmt: OutputFormat) -> f64 {
    let per_khz = f64::from(fmt.bitrate_kbps) * 1000.0 / f64::from(fmt.sample_rate.max(1));
    CODEC_HEADROOM
        .iter()
        .find(|(upper, _)| per_khz <= *upper)
        .map_or(0.0, |&(_, db)| db)
}

/// 导出用的母带规格：标准预设保持 M1 原样（不加余量）；ACX / 播客按真峰值限幅，并按码率留编码余量。
/// 立体声（左右相同的双单声道）只有播客把 LUFS 目标降 10·log10(2) ≈ 3.01 dB：平台按文件测量
/// （BS.1770 把各声道功率相加，AES TD1004 的 -16 LUFS 指立体声文件），不补偿的话立体声文件会响 3 LU。
/// 标准是本程序自己的口径，立体声不补偿，每声道与单声道、App 内试听一样响；ACX 按各声道 RMS 计，不补偿。
/// ACX 的要求虽是采样峰值，但编码会把样点间的峰值重建到样点上（实测 64 kbps 时编码后采样峰值
/// 比编码前高 1 dB，接近编码前的真峰值），只限采样峰值压不住，所以导出时也按真峰值限。
/// 重采样路径（44.1 / 48 kHz）上所有预设都按真峰值限幅（见 `aw_dsp::ConvertedStream`）。
pub(super) fn master_spec(preset: LoudnessPreset, fmt: OutputFormat) -> aw_dsp::MasterSpec {
    let base = preset.dsp().spec();
    match preset {
        LoudnessPreset::Standard => base,
        LoudnessPreset::Acx | LoudnessPreset::Podcast => {
            let dual_mono_db = if preset == LoudnessPreset::Podcast {
                10.0 * f64::from(fmt.channels.max(1)).log10()
            } else {
                0.0
            };
            aw_dsp::MasterSpec {
                target_db: base.target_db - dual_mono_db,
                true_peak: true,
                ..base
            }
            .with_headroom(codec_headroom_db(fmt))
        }
    }
}

/// 总线已按实际交付声道测量，播客不再做双单声道补偿。独立左右声道平分编码预算。
pub(super) fn mixed_spec(preset: LoudnessPreset, fmt: OutputFormat) -> aw_dsp::MasterSpec {
    let spec = aw_dsp::MasterSpec {
        true_peak: true,
        ..preset.dsp().spec()
    };
    match preset {
        LoudnessPreset::Standard => spec,
        _ => spec.with_headroom(codec_headroom_db(OutputFormat {
            bitrate_kbps: fmt.bitrate_kbps / fmt.channels,
            ..fmt
        })),
    }
}

/// ACX / 播客用了过低的码率时的警告（界面不会给这样的组合，只有直接调接口才会碰到）。
pub(super) fn low_bitrate_warning(preset: LoudnessPreset, fmt: OutputFormat) -> Option<String> {
    let min = min_strict_bitrate(fmt);
    let name = match preset {
        LoudnessPreset::Standard => return None,
        LoudnessPreset::Acx => "ACX",
        LoudnessPreset::Podcast => "播客",
    };
    (fmt.bitrate_kbps < min).then(|| {
        format!(
            "码率 {} kbps 低于 {min} kbps：{} Hz {} 声道下编码后的峰值或响度可能达不到{name}的要求，建议改用 {min} kbps 或更高",
            fmt.bitrate_kbps, fmt.sample_rate, fmt.channels
        )
    })
}

/// 按码率预估 `ms` 毫秒音频的字节数（含余量）。
pub(super) fn estimated_bytes(ms: u64, bitrate_kbps: u32) -> u64 {
    (ms as f64 * f64::from(bitrate_kbps) / 8.0 * SIZE_MARGIN) as u64
}

pub(super) fn too_large(name: &str, bytes: u64) -> ExportError {
    let gb = bytes as f64 / 1024f64.powi(3);
    ExportError::TooLarge {
        message: format!(
            "「{name}」预计约 {gb:.1} GB，超过 M4B 单个文件 4 GB 的上限{TOO_LARGE_HINT}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(rate: u32, ch: u32, kbps: u32) -> OutputFormat {
        OutputFormat {
            sample_rate: rate,
            channels: ch,
            bitrate_kbps: kbps,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// 审查 I2：编码余量按码率给，标准预设不加（保持 M1 逐位不变）。
    #[test]
    fn master_spec_adds_codec_headroom_by_bitrate() {
        let ceiling = |p, rate, kbps| master_spec(p, fmt(rate, 1, kbps)).ceiling_db;
        assert_eq!(ceiling(LoudnessPreset::Standard, 24_000, 48), -3.0);
        assert_eq!(
            master_spec(LoudnessPreset::Standard, fmt(24_000, 1, 64)),
            aw_dsp::LoudnessPreset::Standard.spec()
        );
        // 余量按“每 kHz 采样率的码率”分档：同样 64 kbps，48 kHz 比 24 kHz 留得多
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 48), -5.5)); // 2.0
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 64), -5.5)); // 2.67
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 128), -3.8)); // 5.33
        assert!(near(ceiling(LoudnessPreset::Podcast, 24_000, 64), -3.5));
        assert!(near(ceiling(LoudnessPreset::Podcast, 24_000, 32), -4.5)); // 1.33
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 64), -6.5)); // 1.33
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 96), -5.5)); // 2.0
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 128), -5.5)); // 2.67
        assert!(near(ceiling(LoudnessPreset::Acx, 44_100, 128), -4.3)); // 2.90
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 192), -4.3)); // 4.0
        assert!(near(ceiling(LoudnessPreset::Acx, 44_100, 192), -4.3)); // 4.35
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 256), -3.8)); // 5.33
        // 编码会把样点间峰值“搬”到样点上，ACX 只限采样峰值压不住，导出时也按真峰值限
        assert!(master_spec(LoudnessPreset::Acx, fmt(24_000, 1, 64)).true_peak);
        assert!(master_spec(LoudnessPreset::Podcast, fmt(24_000, 1, 64)).true_peak);
        assert!(!master_spec(LoudnessPreset::Standard, fmt(24_000, 1, 64)).true_peak);
    }

    /// 复审 M1：余量表的每个边界含在本档里，刚过边界落到下一档；表从小到大排列、余量递减。
    #[test]
    fn codec_headroom_table_boundaries() {
        // per_khz = kbps × 1000 / 采样率；采样率取 1000 时 per_khz 就是 kbps，方便逐点核对
        let at = |kbps: u32| codec_headroom_db(fmt(1_000, 1, kbps));
        assert!(
            CODEC_HEADROOM
                .windows(2)
                .all(|w| w[0].0 < w[1].0 && w[0].1 > w[1].1)
        );
        for (i, &(upper, db)) in CODEC_HEADROOM.iter().enumerate() {
            if !upper.is_finite() {
                continue;
            }
            let rate = 1_000_000;
            let kbps = (upper * 1000.0).round() as u32; // per_khz 正好是边界
            assert!(
                near(codec_headroom_db(fmt(rate, 1, kbps)), db),
                "边界 {upper}"
            );
            let next = CODEC_HEADROOM[i + 1].1;
            assert!(
                near(codec_headroom_db(fmt(rate, 1, kbps + 1)), next),
                "过边界 {upper}"
            );
        }
        assert!(near(at(1), 3.5));
        assert!(near(at(1_000), 0.8));
        // 界面开放的码率点离边界都至少 0.1 kbps/kHz
        for kbps in [32u32, 48, 64, 96, 128, 160, 192, 256] {
            for rate in [24_000u32, 44_100, 48_000] {
                let r = f64::from(kbps) * 1000.0 / f64::from(rate);
                let gap = CODEC_HEADROOM
                    .iter()
                    .map(|(u, _)| (u - r).abs())
                    .fold(f64::INFINITY, f64::min);
                assert!(gap >= 0.1, "{kbps} kbps @ {rate} Hz（{r:.2}）离边界太近");
            }
        }
    }

    /// 复审 I1（方案 a）：立体声只有播客降 3.01 dB；标准、ACX 不变。
    #[test]
    fn only_podcast_compensates_stereo_loudness() {
        let target = |p, ch| master_spec(p, fmt(24_000, ch, 64)).target_db;
        let dual = 10.0 * 2f64.log10();
        assert!(near(target(LoudnessPreset::Podcast, 2), -16.0 - dual));
        assert!(near(target(LoudnessPreset::Podcast, 1), -16.0));
        assert_eq!(target(LoudnessPreset::Standard, 2), -18.0);
        assert_eq!(
            target(LoudnessPreset::Acx, 2),
            target(LoudnessPreset::Acx, 1)
        );
    }
}
