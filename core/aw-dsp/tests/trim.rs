// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_dsp::trim_range;

const SR: u32 = 24_000;

fn sine(n: usize, amp: f32) -> Vec<f32> {
    (0..n)
        .map(|i| amp * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / SR as f32).sin())
        .collect()
}

fn square(n: usize, amp: f32) -> Vec<f32> {
    (0..n)
        .map(|i| if i % 2 == 0 { amp } else { -amp })
        .collect()
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

#[test]
fn trims_leading_and_trailing_silence_with_margin() {
    let s = [vec![0.0; 12_000], sine(24_000, 0.5), vec![0.0; 12_000]].concat();
    assert_eq!(trim_range(&s, SR), Some(12_000 - 720..36_000 + 720));
}

#[test]
fn keeps_margin_clamped_at_edges() {
    let s = [vec![0.0; 100], sine(24_000, 0.5), vec![0.0; 100]].concat();
    assert_eq!(trim_range(&s, SR), Some(0..s.len()));
}

#[test]
fn all_below_threshold_is_none() {
    let s = square(24_000, db(-50.0));
    assert_eq!(trim_range(&s, SR), None);
    assert_eq!(trim_range(&[], SR), None);
}

#[test]
fn just_above_threshold_is_kept() {
    // 方波 RMS = 振幅：-44 dBFS 高于阈值，-46 dBFS 低于阈值
    let loud = [vec![0.0; 4800], square(4800, db(-44.0)), vec![0.0; 4800]].concat();
    assert_eq!(trim_range(&loud, SR), Some(4800 - 720..9600 + 720));
    let quiet = [vec![0.0; 4800], square(4800, db(-46.0)), vec![0.0; 4800]].concat();
    assert_eq!(trim_range(&quiet, SR), None);
}

#[test]
fn shorter_than_window_is_handled() {
    let s = square(100, 0.5);
    assert_eq!(trim_range(&s, SR), Some(0..100));
    // 最后一个不完整窗也要算
    let tail = [vec![0.0; 960], square(100, 0.5)].concat();
    assert_eq!(trim_range(&tail, SR), Some(960 - 720..1060));
}
