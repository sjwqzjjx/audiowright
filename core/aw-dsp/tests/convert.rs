// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 输出采样率转换：母带测量与增益在章采样率（24 kHz）上做，带限 sinc 重采样到 44.1 / 48 kHz，
//! 再在输出采样率上限幅。核对：波形保真、长度精确、响度偏差 ≤ 0.1 LU、输出采样率上的峰值。

mod common;

use aw_dsp::{
    ConvertedStream, LoudnessPreset, MasteredStream, MemorySource, PauseRules, Segment,
    SegmentKind::*, SincResampler, measure_chapter_levels, plan_chapter, resampled_len,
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

/// 峰值要求在输出采样率上成立：播客真峰值 ≤ -1 dBTP，ACX 与标准采样峰值 ≤ -3 dBFS。
#[test]
fn peak_limits_hold_at_the_output_rate() {
    let segs = chapter();
    for to in [44_100, 48_000] {
        let (pod, _) = converted(&segs, LoudnessPreset::Podcast, to, 4096);
        let (_, _, tp) = measure(&pod, to);
        assert!(tp <= -1.0, "播客 {to} Hz 真峰值 {tp:.2}");
        for preset in [LoudnessPreset::Acx, LoudnessPreset::Standard] {
            let (out, _) = converted(&segs, preset, to, 4096);
            let (_, sp, _) = measure(&out, to);
            assert!(sp <= -3.0 + 1e-6, "{preset:?} {to} Hz 采样峰值 {sp:.2}");
        }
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
