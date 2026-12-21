// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 响度预设（M2 §11-3）：标准 / ACX / 播客。用 ebur128 独立核对积分响度和真峰值。

mod common;

use aw_dsp::{
    ChapterLevels, Limiter, LoudnessPreset, MasteredStream, MemorySource, OutputMeter, PauseRules,
    Segment, SegmentKind::*, TruePeakEstimator, master_chapter, measure_chapter,
    measure_chapter_levels, plan_chapter,
};
use common::*;
use ebur128::{EbuR128, Mode};

fn db(lin: f64) -> f64 {
    20.0 * lin.log10()
}

/// 独立的参考测量：积分响度、采样峰值、真峰值（dB）。
fn reference(samples: &[f32]) -> (f64, f64, f64) {
    let mut m = EbuR128::new(1, SR, Mode::I | Mode::SAMPLE_PEAK | Mode::TRUE_PEAK).unwrap();
    m.add_frames_f32(samples).unwrap();
    (
        m.loudness_global().unwrap(),
        db(m.sample_peak(0).unwrap()),
        db(m.true_peak(0).unwrap()),
    )
}

fn rms_db(samples: &[f32]) -> f64 {
    let sum: f64 = samples.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    10.0 * (sum / samples.len() as f64).log10()
}

/// 像人声的一章：几个频率混合、有起伏，句间有停顿。
fn voice_chapter(amp: f32) -> Vec<Segment<MemorySource>> {
    (0..12)
        .map(|i| {
            let n = (1.4 * SR as f32) as usize;
            let samples: Vec<f32> = (0..n)
                .map(|k| {
                    let t = k as f32 / SR as f32;
                    let env = 0.6 + 0.4 * (t * 3.0 + i as f32).sin();
                    let w = std::f32::consts::TAU;
                    amp * env
                        * (0.6 * (w * 180.0 * t).sin()
                            + 0.3 * (w * 720.0 * t + 0.3).sin()
                            + 0.25 * (w * 2400.0 * t + 1.1).sin())
                })
                .collect();
            Segment {
                id: i,
                kind: if i % 2 == 0 { Narration } else { Dialogue },
                para_idx: (i / 3) as u32,
                pause_ms: 0,
                source: Some(MemorySource::new(SR, samples)),
            }
        })
        .collect()
}

fn master_with(segs: &[Segment<MemorySource>], preset: LoudnessPreset) -> Vec<f32> {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, segs).unwrap();
    let mut m = MasteredStream::with_preset(&plan, segs, levels, preset);
    collect(|n| m.next_block(n).unwrap(), 4096)
}

#[test]
fn levels_lufs_matches_measure_chapter() {
    let segs = voice_chapter(0.3);
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, &segs).unwrap();
    assert_eq!(
        levels.lufs.to_bits(),
        measure_chapter(&plan, &segs).unwrap().to_bits()
    );
    let pre = premaster(&plan, &segs, 4096);
    assert!((levels.rms_db - rms_db(&pre)).abs() < 1e-6, "{levels:?}");
}

#[test]
fn standard_preset_equals_default_master() {
    let segs = voice_chapter(0.3);
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let mut old = master_chapter(&plan, &segs).unwrap();
    let a = collect(|n| old.next_block(n).unwrap(), 4096);
    let b = master_with(&segs, LoudnessPreset::Standard);
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn standard_preset_hits_minus_18_lufs_and_minus_3_dbfs() {
    for amp in [0.05, 0.3, 0.9] {
        let out = master_with(&voice_chapter(amp), LoudnessPreset::Standard);
        let (lufs, peak, _) = reference(&out);
        assert!((lufs + 18.0).abs() <= 1.0, "amp {amp}: {lufs} LUFS");
        assert!(peak <= -3.0 + 1e-6, "amp {amp}: 峰值 {peak}");
    }
}

#[test]
fn acx_preset_rms_in_range_and_peak_below_minus_3() {
    for amp in [0.05, 0.3, 0.9] {
        let out = master_with(&voice_chapter(amp), LoudnessPreset::Acx);
        let rms = rms_db(&out);
        let (_, peak, _) = reference(&out);
        assert!((-23.0..=-18.0).contains(&rms), "amp {amp}: RMS {rms}");
        assert!(
            (rms + 20.0).abs() <= 1.5,
            "amp {amp}: RMS {rms} 离目标 -20 太远"
        );
        assert!(peak <= -3.0 + 1e-6, "amp {amp}: 峰值 {peak}");
    }
}

#[test]
fn podcast_preset_hits_minus_16_lufs_and_minus_1_dbtp() {
    for amp in [0.05, 0.3, 0.9] {
        let out = master_with(&voice_chapter(amp), LoudnessPreset::Podcast);
        let (lufs, _, tp) = reference(&out);
        assert!((lufs + 16.0).abs() <= 1.0, "amp {amp}: {lufs} LUFS");
        assert!(tp <= -1.0, "amp {amp}: 真峰值 {tp} dBTP");
    }
}

/// fs/4、相位 45° 的正弦：采样点都在 ±0.707A，真峰值是 A（比采样峰值高 3 dB）。
fn quarter_rate_sine(n: usize, amp: f32) -> Vec<f32> {
    (0..n)
        .map(|k| amp * (std::f32::consts::FRAC_PI_2 * k as f32 + std::f32::consts::FRAC_PI_4).sin())
        .collect()
}

#[test]
fn true_peak_estimator_finds_inter_sample_peak() {
    let x = quarter_rate_sine(4800, 0.5);
    let sample_peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((db(f64::from(sample_peak)) - db(0.5 / 2f64.sqrt())).abs() < 0.01);
    let mut est = TruePeakEstimator::new();
    let mut tp = 0f32;
    let mut out = Vec::new();
    for &v in &x {
        if let Some((s, p)) = est.push(v) {
            out.push(s);
            tp = tp.max(p);
        }
    }
    for (s, p) in est.flush() {
        out.push(s);
        tp = tp.max(p);
    }
    assert_eq!(out, x, "估算器要原样输出样本（只是延迟）");
    assert!(
        (db(f64::from(tp)) - db(0.5)).abs() < 0.2,
        "估算真峰值 {}",
        db(f64::from(tp))
    );
}

#[test]
fn true_peak_limiter_catches_inter_sample_peaks() {
    // 采样峰值 -3 dBFS，真峰值 0 dBTP
    let x = quarter_rate_sine(24_000, 1.0);
    let mut sample_lim = Limiter::with_ceiling(SR, -1.0, false);
    let mut a = sample_lim.process(&x);
    a.extend(sample_lim.flush());
    let (_, _, tp_a) = reference(&a);
    assert!(tp_a > -0.5, "只看采样峰值的限幅器拦不住：{tp_a}");
    let mut tp_lim = Limiter::with_ceiling(SR, -1.0, true);
    let mut b = Vec::new();
    for chunk in x.chunks(777) {
        b.extend(tp_lim.process(chunk));
    }
    b.extend(tp_lim.flush());
    assert_eq!(b.len(), x.len());
    let (_, _, tp_b) = reference(&b);
    assert!(tp_b <= -1.0, "真峰值 {tp_b} dBTP");
}

#[test]
fn default_limiter_is_the_sample_peak_minus_3_limiter() {
    let mut s = tone(48_000, 440.0, 2.0, SR);
    s[30_000] = 1.0;
    let mut a = Limiter::new(SR);
    let mut b = Limiter::with_ceiling(SR, -3.0, false);
    let mut x = a.process(&s);
    x.extend(a.flush());
    let mut y = b.process(&s);
    y.extend(b.flush());
    assert!(x.iter().zip(&y).all(|(p, q)| p.to_bits() == q.to_bits()));
}

#[test]
fn preset_gain_uses_its_own_measure() {
    let levels = ChapterLevels {
        lufs: -20.0,
        rms_db: -25.0,
    };
    assert!((LoudnessPreset::Standard.spec().gain_db(levels) - 2.0).abs() < 1e-9);
    assert!((LoudnessPreset::Podcast.spec().gain_db(levels) - 4.0).abs() < 1e-9);
    assert!((LoudnessPreset::Acx.spec().gain_db(levels) - 5.0).abs() < 1e-9);
    let silent = ChapterLevels {
        lufs: f64::NEG_INFINITY,
        rms_db: f64::NEG_INFINITY,
    };
    for p in [
        LoudnessPreset::Standard,
        LoudnessPreset::Acx,
        LoudnessPreset::Podcast,
    ] {
        assert_eq!(p.spec().gain_db(silent), 0.0);
    }
}

/// 一句“人声”（-20 dB 左右的正弦）中间夹一段给定电平的噪声。
fn with_gap_noise(noise_db: f64) -> Vec<f32> {
    let noise_amp = 10f64.powf(noise_db / 20.0) * 2f64.sqrt();
    let mut v = tone(SR as usize, 300.0, 0.14, SR);
    let mut seed = 12345u32;
    v.extend((0..SR as usize / 2).map(|_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let u = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
        // 均匀分布的 RMS 是幅度 / √3；按 √2 的幅度给出来再换算
        (noise_amp as f32 / 2f32.sqrt()) * u * 3f32.sqrt()
    }));
    v.extend(tone(SR as usize, 300.0, 0.14, SR));
    v.extend(std::iter::repeat_n(0.0, SR as usize)); // 数字静音：不算底噪
    v
}

#[test]
fn output_meter_reports_noise_floor_ignoring_digital_silence() {
    let mut m = OutputMeter::new(SR);
    for chunk in with_gap_noise(-50.0).chunks(1000) {
        m.feed(chunk);
    }
    let s = m.stats();
    let floor = s.noise_floor_db.expect("有底噪");
    assert!((floor + 50.0).abs() < 1.5, "底噪 {floor}");
    assert!(
        s.peak_dbfs < -16.0 && s.peak_dbfs > -18.0,
        "峰值 {}",
        s.peak_dbfs
    );
    let warnings = LoudnessPreset::Acx.check(&s);
    assert!(warnings.iter().any(|w| w.contains("底噪")), "{warnings:?}");

    let mut quiet = OutputMeter::new(SR);
    quiet.feed(&with_gap_noise(-70.0));
    let s = quiet.stats();
    assert!(s.noise_floor_db.unwrap() < -65.0);
    assert!(
        !LoudnessPreset::Acx
            .check(&s)
            .iter()
            .any(|w| w.contains("底噪"))
    );
}

#[test]
fn checks_flag_out_of_range_levels() {
    let mut m = OutputMeter::new(SR);
    m.feed(&tone(SR as usize, 300.0, 0.02, SR)); // RMS 约 -37 dB
    let w = LoudnessPreset::Acx.check(&m.stats());
    assert!(w.iter().any(|w| w.contains("RMS")), "{w:?}");
    assert!(LoudnessPreset::Standard.check(&m.stats()).is_empty());
}

#[test]
fn preset_master_is_deterministic_across_block_sizes() {
    let segs = voice_chapter(0.3);
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, &segs).unwrap();
    for preset in [LoudnessPreset::Acx, LoudnessPreset::Podcast] {
        let mut a = MasteredStream::with_preset(&plan, &segs, levels, preset);
        let mut b = MasteredStream::with_preset(&plan, &segs, levels, preset);
        let x = collect(|n| a.next_block(n).unwrap(), 4096);
        let y = collect(|n| b.next_block(n).unwrap(), 333);
        assert_eq!(x.len() as u64, plan.total_samples);
        assert!(x.iter().zip(&y).all(|(p, q)| p.to_bits() == q.to_bits()));
    }
}

/// 报告用：三档在三种输入电平下的实测值（`--nocapture` 可见）。
#[test]
fn print_measured_levels_for_report() {
    for preset in [
        LoudnessPreset::Standard,
        LoudnessPreset::Acx,
        LoudnessPreset::Podcast,
    ] {
        for amp in [0.05, 0.3, 0.9] {
            let out = master_with(&voice_chapter(amp), preset);
            let (lufs, peak, tp) = reference(&out);
            println!(
                "{preset:?} amp={amp}: {lufs:.2} LUFS, RMS {:.2} dB, 采样峰值 {peak:.2} dBFS, 真峰值 {tp:.2} dBTP",
                rms_db(&out)
            );
        }
    }
}

/// 峰值很高的一章：安静的底子上夹 fs/4 相位 45° 的短促爆发（采样峰值看不出的句间峰）。
fn peaky_chapter() -> Vec<Segment<MemorySource>> {
    (0..6)
        .map(|i| {
            let mut v = tone(SR as usize * 2, 220.0, 0.08, SR);
            for start in (2000..v.len() - 200).step_by(4000) {
                let burst = quarter_rate_sine(120, 0.9);
                v[start..start + 120].copy_from_slice(&burst);
            }
            Segment {
                id: i,
                kind: Narration,
                para_idx: i as u32,
                pause_ms: 0,
                source: Some(MemorySource::new(SR, v)),
            }
        })
        .collect()
}

#[test]
fn presets_hold_peaks_on_peaky_content() {
    let segs = peaky_chapter();
    let pod = master_with(&segs, LoudnessPreset::Podcast);
    let (lufs, _, tp) = reference(&pod);
    println!("Podcast 高峰值: {lufs:.2} LUFS, 真峰值 {tp:.2} dBTP");
    assert!(tp <= -1.0, "真峰值 {tp}");
    assert!((lufs + 16.0).abs() <= 1.0, "{lufs}");
    let acx = master_with(&segs, LoudnessPreset::Acx);
    let (_, peak, _) = reference(&acx);
    let rms = rms_db(&acx);
    println!("ACX 高峰值: RMS {rms:.2} dB, 采样峰值 {peak:.2} dBFS");
    assert!(peak <= -3.0 + 1e-6, "{peak}");
    assert!((-23.0..=-18.0).contains(&rms), "{rms}");
}

/// 稳态正弦的幅度（= 真峰值）：√(2·均方)，只看中间一段（避开限幅器起压的过渡）。
fn steady_amplitude(y: &[f32]) -> f64 {
    let mid = &y[y.len() / 4..y.len() * 3 / 4];
    let ms: f64 = mid
        .iter()
        .map(|&v| f64::from(v) * f64::from(v))
        .sum::<f64>()
        / mid.len() as f64;
    (2.0 * ms).sqrt()
}

/// 审查 M7：接近 fs/2 的正弦，4 倍过采样会低估真峰值。真峰值限幅后的实际幅度必须 ≤ -1 dBTP。
#[test]
fn true_peak_limiter_holds_near_nyquist() {
    for (ratio, phase) in [
        (0.45f32, 0.0f32),
        (0.45, 0.7),
        (0.47, 1.3),
        (0.40, 0.4),
        (0.33, 0.2),
    ] {
        let x: Vec<f32> = (0..48_000)
            .map(|k| (std::f32::consts::TAU * ratio * k as f32 + phase).sin())
            .collect();
        let mut lim = Limiter::with_ceiling(SR, -1.0, true);
        let mut y = lim.process(&x);
        y.extend(lim.flush());
        let amp = db(steady_amplitude(&y));
        assert!(amp <= -1.0, "{ratio}·fs 相位 {phase}：真峰值 {amp:.3} dBTP");
        assert!(amp >= -1.6, "{ratio}·fs：压得太多 {amp:.3} dBTP");
    }
}

/// 高精度参考真峰值：8 倍过采样、每侧 32 个样本的 Hann 窗 sinc。
fn reference_tp_8x(x: &[f32]) -> f64 {
    const OS: usize = 8;
    const HALF: usize = 32;
    let phases: Vec<Vec<f64>> = (1..OS)
        .map(|p| {
            let f = p as f64 / OS as f64;
            (0..2 * HALF)
                .map(|j| {
                    let u = f - (j as f64 - (HALF as f64 - 1.0));
                    let s = if u == 0.0 {
                        1.0
                    } else {
                        (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u)
                    };
                    s * 0.5 * (1.0 + (std::f64::consts::PI * u / HALF as f64).cos())
                })
                .collect()
        })
        .collect();
    let mut peak = x.iter().fold(0f64, |m, &v| m.max(f64::from(v).abs()));
    for c in HALF - 1..x.len().saturating_sub(HALF) {
        let win = &x[c + 1 - HALF..c + 1 + HALF];
        for coefs in &phases {
            let acc: f64 = win.iter().zip(coefs).map(|(&v, &k)| f64::from(v) * k).sum();
            peak = peak.max(acc.abs());
        }
    }
    db(peak)
}

/// 同相谐波叠成的脉冲串（基频 130 Hz，谐波到 11 kHz），按音节起伏，夹擦音噪声：尖峰多、高频多。
fn pulse_chapter() -> Vec<Segment<MemorySource>> {
    (0..6)
        .map(|i| {
            let f0 = 110.0 + 10.0 * i as f64;
            let harmonics = (11_000.0 / f0) as usize;
            let mut seed = 99u32 + i as u32;
            let v: Vec<f32> = (0..(1.4 * SR as f64) as usize)
                .map(|k| {
                    let t = k as f64 / SR as f64;
                    if (k / 2400) % 5 == 4 {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        return (0.25 * (f64::from(seed >> 8) / f64::from(1u32 << 24) * 2.0 - 1.0))
                            as f32;
                    }
                    let env = 0.5 + 0.5 * (std::f64::consts::TAU * 4.0 * t + i as f64).sin();
                    let s: f64 = (1..=harmonics)
                        .map(|h| {
                            (std::f64::consts::TAU * f0 * h as f64 * t).sin() / (h as f64).sqrt()
                        })
                        .sum();
                    (0.04 * env * s).clamp(-1.0, 1.0) as f32
                })
                .collect();
            Segment {
                id: i,
                kind: Narration,
                para_idx: i as u32,
                pause_ms: 0,
                source: Some(MemorySource::new(SR, v)),
            }
        })
        .collect()
}

/// 审查 I2 / M7：高频多、尖峰多的内容，播客档按 BS.1770 真峰值（ebur128，4 倍过采样）≤ -1 dBTP。
/// 8 倍参考只打印：谐波一直到 11 kHz（贴近 24 kHz 采样的奈奎斯特频率）时，各种有限长插值
/// 滤波器的读数会差到 1 dB，平台和标准用的是 4 倍的 BS.1770 读数。
#[test]
fn podcast_true_peak_holds_on_pulse_content() {
    let out = master_with(&pulse_chapter(), LoudnessPreset::Podcast);
    let tp8 = reference_tp_8x(&out);
    let (lufs, _, tp) = reference(&out);
    println!("脉冲内容 播客：{lufs:.2} LUFS，BS.1770 真峰值 {tp:.2} dBTP（8 倍参考 {tp8:.2}）");
    assert!(tp <= -1.0, "真峰值 {tp:.3} dBTP");
    assert!((lufs + 16.0).abs() <= 1.0, "{lufs}");
}

/// 审查 M1：数字静音和 -55 dB 噪声相邻、边界落在窗口中间时，底噪不能被零样本稀释成低于 -60 dB。
#[test]
fn noise_floor_is_not_diluted_by_partial_digital_silence() {
    let noise_amp = 10f64.powf(-55.0 / 20.0) as f32 * 3f32.sqrt();
    let mut seed = 7u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        noise_amp * ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
    };
    let mut v = tone(SR as usize, 300.0, 0.14, SR);
    // 数字静音 0.5 s + 半个窗口，再接 0.3 s 噪声：每个跨边界的窗口里零样本都不到一半
    v.extend(std::iter::repeat_n(0.0, SR as usize / 2 + 600));
    v.extend((0..SR as usize * 3 / 10).map(|_| noise()));
    v.extend(tone(SR as usize, 300.0, 0.14, SR));
    let mut m = OutputMeter::new(SR);
    m.feed(&v);
    let floor = m.stats().noise_floor_db.unwrap();
    assert!((floor + 55.0).abs() < 1.5, "底噪 {floor:.2}");
}

/// 审查 I2：给编码留余量时，母带按降低后的上限限幅。
#[test]
fn headroom_lowers_the_ceiling() {
    let segs = peaky_chapter();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, &segs).unwrap();
    let acx = LoudnessPreset::Acx.spec().with_headroom(0.8);
    assert!((acx.ceiling_db + 3.8).abs() < 1e-9);
    let mut m = MasteredStream::with_spec(&plan, &segs, levels, acx);
    let out = collect(|n| m.next_block(n).unwrap(), 4096);
    let (_, peak, _) = reference(&out);
    assert!(peak <= -3.8 + 1e-6, "{peak}");
    let pod = LoudnessPreset::Podcast.spec().with_headroom(0.8);
    let mut m = MasteredStream::with_spec(&plan, &segs, levels, pod);
    let out = collect(|n| m.next_block(n).unwrap(), 4096);
    let (_, _, tp) = reference(&out);
    assert!(tp <= -1.8, "{tp}");
    // 余量不能是负数（不会把上限抬高）
    assert_eq!(
        LoudnessPreset::Acx.spec().with_headroom(-1.0).ceiling_db,
        -3.0
    );
}
