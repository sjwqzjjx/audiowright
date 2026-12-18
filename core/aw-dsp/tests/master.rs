// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use aw_dsp::{
    Limiter, MemorySource, PauseRules, Segment, SegmentKind::*, chapter_gain_db, master_chapter,
    measure_lufs, plan_chapter,
};
use common::*;

const CEILING: f32 = 0.707_945_8; // -3 dBFS

fn limit_all(input: &[f32], block: usize) -> Vec<f32> {
    let mut lim = Limiter::new(SR);
    let mut out = Vec::new();
    for chunk in input.chunks(block) {
        out.extend(lim.process(chunk));
    }
    out.extend(lim.flush());
    out
}

fn peak(s: &[f32]) -> f32 {
    s.iter().fold(0.0, |m, v| m.max(v.abs()))
}

#[test]
fn limiter_peak_below_ceiling() {
    let mut s = tone(48_000, 440.0, 2.0, SR); // +6 dBFS 正弦
    s[30_000] = 1.0;
    s.extend(std::iter::repeat_n(0.0, 1000));
    s.push(-1.0); // 单个 0 dBFS 尖峰
    let out = limit_all(&s, 1000);
    assert!(peak(&out) <= CEILING, "峰值 {}", peak(&out));
}

#[test]
fn limiter_passes_quiet_signal_unchanged() {
    let s = tone(24_000, 440.0, 0.1, SR);
    let out = limit_all(&s, 333);
    assert_eq!(out, s);
}

#[test]
fn limiter_preserves_length() {
    for block in [1, 7, 120, 5000] {
        assert_eq!(limit_all(&vec![0.5; 10_007], block).len(), 10_007);
    }
}

#[test]
fn limiter_gain_changes_smoothly() {
    // 突然变响：增益要在 5 ms 前瞻内平滑压下去，不能一步跳（直流输入，增益 = 输出 / 输入）
    let s = [vec![0.3; 2400], vec![1.5; 2400]].concat();
    let out = limit_all(&s, 512);
    let gains: Vec<f32> = out.iter().zip(&s).map(|(o, i)| o / i).collect();
    let max_step = gains
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(max_step < 0.01, "增益最大跳变 {max_step}");
    assert!(peak(&out) <= CEILING);
}

#[test]
fn chapter_gain_clamped() {
    assert!((chapter_gain_db(-20.0) - 2.0).abs() < 1e-9);
    assert_eq!(chapter_gain_db(-40.0), 10.0);
    assert_eq!(chapter_gain_db(0.0), -10.0);
    assert_eq!(chapter_gain_db(f64::NEG_INFINITY), 0.0);
}

fn tone_chapter() -> Vec<Segment<MemorySource>> {
    (0..12)
        .map(|i| {
            seg(
                i,
                if i % 2 == 0 { Narration } else { Dialogue },
                (i / 3) as u32,
                1.5,
                0.05 + 0.04 * i as f32,
            )
        })
        .collect()
}

fn master(segs: &[Segment<MemorySource>], block: usize) -> (Vec<f32>, u64, f64) {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let mut m = master_chapter(&plan, segs).unwrap();
    let gain = m.gain_db();
    let out = collect(|n| m.next_block(n).unwrap(), block);
    (out, plan.total_samples, gain)
}

#[test]
fn mastered_integrated_loudness_near_minus_18() {
    let (out, _, _) = master(&tone_chapter(), 4096);
    let lufs = measure_lufs(&out, SR).unwrap();
    assert!((lufs - -18.0).abs() <= 1.0, "{lufs}");
}

#[test]
fn mastered_peak_at_most_minus_3_dbfs() {
    // 安静的底子上带满幅尖峰：句增益和章增益都会往上推，只能靠限幅器
    let mut spiky = tone(36_000, 300.0, 0.02, SR);
    for i in (1000..36_000).step_by(3001) {
        spiky[i] = 1.0;
        spiky[i + 1] = -1.0;
    }
    let segs: Vec<Segment<MemorySource>> = (0..4)
        .map(|i| Segment {
            id: i,
            kind: Narration,
            para_idx: 0,
            pause_ms: 0,
            source: Some(MemorySource::new(SR, spiky.clone())),
        })
        .collect();
    let (out, _, _) = master(&segs, 1000);
    assert!(peak(&out) <= CEILING, "峰值 {}", peak(&out));
}

#[test]
fn two_passes_are_deterministic() {
    let segs = tone_chapter();
    let (a, _, ga) = master(&segs, 4096);
    let (b, _, gb) = master(&segs, 1234);
    assert_eq!(ga, gb);
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn mastered_length_equals_plan_total() {
    for block in [10, 4096] {
        let (out, total, _) = master(&tone_chapter(), block);
        assert_eq!(out.len() as u64, total);
    }
}

#[test]
fn silent_chapter_masters_to_silence() {
    let segs = vec![pause(1, 0, 300)];
    let (out, total, gain) = master(&segs, 1000);
    assert_eq!(gain, 0.0);
    assert_eq!(out.len() as u64, total);
    assert!(out.iter().all(|&v| v == 0.0));
}
