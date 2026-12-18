// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use SegmentKind::*;
use aw_dsp::{
    PauseRules, SegmentKind, measure_lufs, median_gain_db, resample_linear, segment_gain_db,
};

#[test]
fn gain_clamped_to_plus_12() {
    assert_eq!(segment_gain_db(-40.0), 12.0);
}

#[test]
fn gain_clamped_to_minus_12() {
    assert_eq!(segment_gain_db(0.0), -12.0);
}

#[test]
fn gain_inside_range() {
    assert!((segment_gain_db(-23.0) - 3.0).abs() < 1e-9);
}

#[test]
fn non_finite_loudness_gets_full_boost() {
    assert_eq!(segment_gain_db(f64::NEG_INFINITY), 12.0);
}

#[test]
fn median_of_even_and_odd() {
    assert_eq!(median_gain_db(&[3.0, -1.0, 2.0]), 2.0);
    assert_eq!(median_gain_db(&[4.0, 1.0, 2.0, 3.0]), 2.5);
}

#[test]
fn median_defaults_to_zero_when_nothing_measured() {
    assert_eq!(median_gain_db(&[]), 0.0);
}

#[test]
fn measures_sine_close_to_reference() {
    let sr = 24_000;
    let s: Vec<f32> = (0..sr * 3)
        .map(|i| 0.1 * (i as f32 * 2.0 * std::f32::consts::PI * 1000.0 / sr as f32).sin())
        .collect();
    let lufs = measure_lufs(&s, sr).unwrap();
    assert!((lufs - -23.0).abs() < 0.5, "{lufs}");
}

#[test]
fn default_pause_values_match_design() {
    let r = PauseRules::default();
    assert_eq!(
        (
            r.chapter_start_ms,
            r.chapter_end_ms,
            r.after_heading_ms,
            r.paragraph_ms,
            r.speaker_switch_ms,
            r.same_speaker_ms
        ),
        (1500, 1500, 1000, 600, 250, 120)
    );
}

#[test]
fn heading_then_anything_is_1000() {
    let r = PauseRules::default();
    assert_eq!(r.between((Heading, 0), (Narration, 1)), 1000);
    assert_eq!(r.between((Heading, 0), (Dialogue, 0)), 1000);
}

#[test]
fn paragraph_change_is_600() {
    let r = PauseRules::default();
    assert_eq!(r.between((Narration, 1), (Narration, 2)), 600);
    assert_eq!(r.between((Dialogue, 1), (Narration, 2)), 600);
}

#[test]
fn dialogue_narration_switch_is_250() {
    let r = PauseRules::default();
    assert_eq!(r.between((Narration, 3), (Dialogue, 3)), 250);
    assert_eq!(r.between((Dialogue, 3), (Narration, 3)), 250);
}

#[test]
fn same_kind_same_para_is_120() {
    let r = PauseRules::default();
    assert_eq!(r.between((Narration, 3), (Narration, 3)), 120);
    assert_eq!(r.between((Dialogue, 3), (Dialogue, 3)), 120);
}

#[test]
fn heading_wins_over_paragraph() {
    let r = PauseRules::default();
    assert_eq!(r.between((Heading, 0), (Narration, 5)), 1000);
}

#[test]
fn resample_same_rate_is_identity() {
    let s = vec![0.1, 0.2, -0.3];
    assert_eq!(resample_linear(&s, 24_000, 24_000), s);
}

#[test]
fn resample_doubles_length() {
    let s = vec![0.0; 1000];
    assert_eq!(resample_linear(&s, 24_000, 48_000).len(), 2000);
    assert_eq!(resample_linear(&s, 48_000, 24_000).len(), 500);
}

#[test]
fn resample_preserves_linear_ramp() {
    let s: Vec<f32> = (0..100).map(|i| i as f32).collect();
    let up = resample_linear(&s, 24_000, 48_000);
    for (j, v) in up.iter().enumerate().take(198) {
        assert!((v - j as f32 / 2.0).abs() < 1e-4, "{j}: {v}");
    }
    let down = resample_linear(&s, 48_000, 24_000);
    for (j, v) in down.iter().enumerate() {
        assert!((v - (j * 2) as f32).abs() < 1e-4);
    }
}
