// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 输出采样率转换：母带测量与增益在章采样率（24 kHz）上做，带限 sinc 重采样到 44.1 / 48 kHz，
//! 再在输出采样率上限幅。核对：波形保真、长度精确、响度偏差 ≤ 0.1 LU、输出采样率上的峰值。

mod common;

use aw_dsp::{
    ChapterLevels, ConvertedStream, LoudnessPreset, MasteredStream, MemorySource, PauseRules,
    Segment, SegmentKind::*, SincResampler, measure_chapter_levels, plan_chapter, resampled_len,
};
use common::*;
use ebur128::{EbuR128, Mode};

fn db(lin: f64) -> f64 {
    20.0 * lin.log10()
}

/// 积分响度、采样峰值、真峰值（ebur128 在给定采样率上测）。
fn measure(samples: &[f32], rate: u32) -> (f64, f64, f64) {
    let mut m = EbuR128::new(1, rate, Mode::I | Mode::SAMPLE_PEAK | Mode::TRUE_PEAK).unwrap();
    m.add_frames_f32(samples).unwrap();
    (
        m.loudness_global().unwrap(),
        db(m.sample_peak(0).unwrap()),
        db(m.true_peak(0).unwrap()),
    )
}

fn sine(n: usize, freq: f64, rate: u32) -> Vec<f32> {
    (0..n)
        .map(|k| (0.5 * (std::f64::consts::TAU * freq * k as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}

/// 像人声的一章（几个频率混合、有起伏），外加一段高频多、尖峰多的脉冲串。
fn chapter() -> Vec<Segment<MemorySource>> {
    (0..10)
        .map(|i| {
            let n = (1.3 * SR as f64) as usize;
            let f0 = 120.0 + 9.0 * i as f64;
            let samples: Vec<f32> = (0..n)
                .map(|k| {
                    let t = k as f64 / f64::from(SR);
                    let env = 0.55 + 0.45 * (3.0 * t + i as f64).sin();
                    let w = std::f64::consts::TAU;
                    let v = if i % 3 == 2 {
                        (1..=(10_500.0 / f0) as usize)
                            .map(|h| (w * f0 * h as f64 * t).sin() / (h as f64).sqrt())
                            .sum::<f64>()
                            * 0.04
                    } else {
                        0.6 * (w * f0 * t).sin()
                            + 0.3 * (w * 4.0 * f0 * t + 0.3).sin()
                            + 0.2 * (w * 2400.0 * t + 1.1).sin()
                    };
                    (0.3 * env * v).clamp(-1.0, 1.0) as f32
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

fn resample_all(input: &[f32], to: u32) -> Vec<f32> {
    let mut r = SincResampler::new(SR, to).unwrap();
    let want = resampled_len(input.len() as u64, SR, to) as usize;
    let mut out = Vec::new();
    for block in input.chunks(1000) {
        out.extend(r.process(block).unwrap());
    }
    while out.len() < want {
        out.extend(r.flush().unwrap());
    }
    out.truncate(want);
    out
}

#[test]
fn resampled_len_rounds_to_nearest_output_sample() {
    assert_eq!(resampled_len(24_000, 24_000, 48_000), 48_000);
    assert_eq!(resampled_len(24_000, 24_000, 44_100), 44_100);
    assert_eq!(resampled_len(1, 24_000, 44_100), 2); // 1.8375 → 2
    assert_eq!(resampled_len(3, 24_000, 44_100), 6); // 5.5125 → 6
    assert_eq!(resampled_len(7, 24_000, 24_000), 7);
}

/// 带限 sinc：1 kHz 正弦重采样后和理想正弦（无延迟）逐点比，误差低于 -75 dBFS（时间对齐到样本以内）。
#[test]
fn sinc_resampler_reproduces_a_sine_without_delay() {
    for to in [44_100, 48_000] {
        let input = sine(SR as usize, 1000.0, SR);
        let out = resample_all(&input, to);
        let ideal = sine(out.len(), 1000.0, to);
        let edge = to as usize / 20; // 头尾 50 ms 有截断效应，不比
        let err = out[edge..out.len() - edge]
            .iter()
            .zip(&ideal[edge..])
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            db(f64::from(err)) < -75.0,
            "{to} Hz 误差 {:.1} dB",
            db(f64::from(err))
        );
    }
}

#[test]
fn rejects_bad_rates() {
    assert!(SincResampler::new(0, 48_000).is_err());
    assert!(SincResampler::new(24_000, 0).is_err());
}

fn mastered_24k(segs: &[Segment<MemorySource>], preset: LoudnessPreset) -> Vec<f32> {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, segs).unwrap();
    let mut m = MasteredStream::with_preset(&plan, segs, levels, preset);
    collect(|n| m.next_block(n).unwrap(), 4096)
}

fn converted(
    segs: &[Segment<MemorySource>],
    preset: LoudnessPreset,
    to: u32,
    block: usize,
) -> (Vec<f32>, u64) {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, segs).unwrap();
    let target = resampled_len(plan.total_samples, SR, to);
    let gain_only = MasteredStream::with_spec(&plan, segs, levels, preset.spec()).without_limiter();
    let mut c = ConvertedStream::new(gain_only, to, target, preset.spec()).unwrap();
    (collect(|n| c.next_block(n).unwrap(), block), target)
}

/// 输出长度正好是 round(章样本数 × 输出率 / 章采样率)，和分块大小无关、结果逐位相同。
#[test]
fn converted_stream_has_exact_length_and_is_block_size_independent() {
    let segs = chapter();
    for to in [44_100, 48_000] {
        let (a, target) = converted(&segs, LoudnessPreset::Podcast, to, 4096);
        assert_eq!(a.len() as u64, target);
        let (b, _) = converted(&segs, LoudnessPreset::Podcast, to, 333);
        assert_eq!(a, b);
    }
}

/// 响度目标在重采样后不走样：同一预设下，输出采样率上的积分响度与 24 kHz 成品相差 ≤ 0.1 LU。
#[test]
fn loudness_after_resampling_stays_within_0_1_lu() {
    let segs = chapter();
    for preset in [
        LoudnessPreset::Standard,
        LoudnessPreset::Acx,
        LoudnessPreset::Podcast,
    ] {
        let (base, _, _) = measure(&mastered_24k(&segs, preset), SR);
        for to in [44_100, 48_000] {
            let (out, _) = converted(&segs, preset, to, 4096);
            let (lufs, _, _) = measure(&out, to);
            println!("F-METRIC {preset:?} {to} Hz：24 kHz {base:.2} LUFS → {lufs:.2} LUFS");
            assert!(
                (lufs - base).abs() <= 0.1,
                "{preset:?} {to} Hz：{base:.2} → {lufs:.2}"
            );
        }
    }
}

/// 峰值要求在输出采样率上成立，重采样路径一律按真峰值限幅（复审 M2）：
/// 播客真峰值 ≤ -1 dBTP，ACX 与标准真峰值 ≤ -3 dBTP（采样峰值自然也 ≤ -3 dBFS）。
#[test]
fn peak_limits_hold_at_the_output_rate() {
    let segs = chapter();
    for to in [44_100, 48_000] {
        let (pod, _) = converted(&segs, LoudnessPreset::Podcast, to, 4096);
        let (_, _, tp) = measure(&pod, to);
        assert!(tp <= -1.0, "播客 {to} Hz 真峰值 {tp:.2}");
        for preset in [LoudnessPreset::Acx, LoudnessPreset::Standard] {
            let (out, _) = converted(&segs, preset, to, 4096);
            let (_, sp, tp) = measure(&out, to);
            assert!(sp <= -3.0 + 1e-6, "{preset:?} {to} Hz 采样峰值 {sp:.2}");
            assert!(tp <= -3.0 + 0.05, "{preset:?} {to} Hz 真峰值 {tp:.2}");
        }
    }
}

/// 一句：200 Hz 正弦（决定响度），中间插 5 ms 的 11025 Hz、初相 45° 的大音量正弦（决定峰值）。
/// 重采样到 44.1 kHz 后中间段的样点正好落在 ±0.707 倍峰值上：采样峰值比真峰值低 3 dB。
fn inter_sample_peak_segment() -> Vec<Segment<MemorySource>> {
    let n = SR as usize;
    let samples: Vec<f32> = (0..n)
        .map(|k| {
            let t = k as f64 / f64::from(SR);
            let burst = (0.5..0.505).contains(&t);
            let (amp, freq, phase) = if burst {
                (0.9, 11_025.0, std::f64::consts::FRAC_PI_4)
            } else {
                (0.4, 200.0, 0.0)
            };
            (amp * (std::f64::consts::TAU * freq * t + phase).sin()) as f32
        })
        .collect();
    vec![Segment {
        id: 1,
        kind: Narration,
        para_idx: 0,
        pause_ms: 0,
        source: Some(MemorySource::new(SR, samples)),
    }]
}

/// 章增益正好为 `gain_db` 时的测量值。
fn levels_for_gain(spec: aw_dsp::MasterSpec, gain_db: f64) -> ChapterLevels {
    ChapterLevels {
        lufs: spec.target_db - gain_db,
        rms_db: spec.target_db - gain_db,
    }
}

fn standard_44k(segs: &[Segment<MemorySource>], gain_db: f64) -> Vec<f32> {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let spec = LoudnessPreset::Standard.spec();
    let target = resampled_len(plan.total_samples, SR, 44_100);
    let gain_only = MasteredStream::with_spec(&plan, segs, levels_for_gain(spec, gain_db), spec)
        .without_limiter();
    let mut c = ConvertedStream::new(gain_only, 44_100, target, spec).unwrap();
    collect(|n| c.next_block(n).unwrap(), 4096)
}

/// 复审 M2：标准预设在重采样路径上也按真峰值限幅。先不加增益测一次，再把章增益调到
/// 让真峰值落在 -1.5 dBTP（采样峰值低约 3 dB，只限采样峰值时实测限幅后真峰值 -2.44），限幅后真峰值须 ≤ -3 dBTP。
#[test]
fn standard_preset_limits_true_peak_when_resampling() {
    let segs = inter_sample_peak_segment();
    let (_, _, tp0) = measure(&standard_44k(&segs, 0.0), 44_100);
    let gain = -1.5 - tp0;
    assert!(gain.abs() < 10.0, "测试信号电平不合适：{tp0:.2}");
    let (_, sp, tp) = measure(&standard_44k(&segs, gain), 44_100);
    println!("F-METRIC 标准 44.1 kHz 限幅后 真峰值 {tp:.2} dBTP（采样峰值 {sp:.2} dBFS）");
    assert!(
        tp <= -3.0 + 0.05,
        "标准 44.1 kHz 真峰值 {tp:.2}（采样峰值 {sp:.2}）"
    );
}

/// 输入里第 `at` 个样本处一个脉冲，其余为 0。
fn impulses(n: usize, at: &[usize]) -> Vec<f32> {
    let mut v = vec![0.0; n];
    at.iter().for_each(|&i| v[i] = 0.8);
    v
}

fn argmax_near(x: &[f32], center: u64, radius: u64) -> u64 {
    let lo = center.saturating_sub(radius) as usize;
    let hi = ((center + radius) as usize).min(x.len() - 1);
    (lo..=hi)
        .max_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs()))
        .unwrap() as u64
}

/// 复审 M6：30 分钟以上的长章也不漂移。开头、中间、结尾的脉冲在输出里都落在
/// resampled_len(脉冲位置) 上，偏差 ≤ 1 个输出样本；总长正好是 resampled_len(总长)。
/// 只测 44.1 kHz：24→44.1 的比例 1.8375 在二进制浮点里不能精确表示，会漂移的话就在这里；
/// 24→48 是精确的 2 倍（调试构建下 31 分钟要跑约 30 秒，两个都测太慢）。
#[test]
fn long_chapter_does_not_drift() {
    let n = 31 * 60 * SR as usize;
    let at = [100, n / 2 + 7, n - 2_000];
    let input = impulses(n, &at);
    let to = 44_100;
    let out = resample_all(&input, to);
    assert_eq!(out.len() as u64, resampled_len(n as u64, SR, to));
    for &i in &at {
        let want = resampled_len(i as u64, SR, to);
        let got = argmax_near(&out, want, 50);
        assert!(
            got.abs_diff(want) <= 1,
            "{to} Hz 第 {i} 个输入样本的脉冲在 {got}，应在 {want}"
        );
    }
}

/// 只去掉限幅器时，其他处理（增益）与原来逐位相同：小信号不触发限幅，两者输出一致。
#[test]
fn without_limiter_only_skips_the_limiter() {
    let segs = vec![
        seg(1, Narration, 0, 1.0, 0.05),
        seg(2, Dialogue, 0, 1.0, 0.04),
    ];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let levels = measure_chapter_levels(&plan, &segs).unwrap();
    let spec = LoudnessPreset::Standard.spec();
    let mut a = MasteredStream::with_spec(&plan, &segs, levels, spec);
    let mut b = MasteredStream::with_spec(&plan, &segs, levels, spec).without_limiter();
    let a = collect(|n| a.next_block(n).unwrap(), 1024);
    let b = collect(|n| b.next_block(n).unwrap(), 1024);
    assert_eq!(a.len(), b.len());
    let peak = b.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(db(f64::from(peak)) < -3.0, "测试信号不该触发限幅");
    // 限幅器有前瞻延迟、flush 后长度一致；没触发时内容也一致
    assert_eq!(a, b);
}
