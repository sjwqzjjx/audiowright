// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_dsp::{BusMeter, StereoLimiter};

#[test]
fn stereo_power_sums_for_lufs_but_averages_for_rms() {
    let tone: Vec<_> = (0..48000)
        .map(|i| (i as f32 * std::f32::consts::TAU / 48.).sin() * 0.2)
        .collect();
    let mut mono = BusMeter::new(48000, 1).unwrap();
    mono.feed(&tone).unwrap();
    let mut stereo = BusMeter::new(48000, 2).unwrap();
    assert!(stereo.feed(&[0.0]).is_err());
    for block in tone.chunks(321) {
        stereo
            .feed(&block.iter().flat_map(|&x| [x, -x]).collect::<Vec<_>>())
            .unwrap();
    }
    let a = mono.levels().unwrap();
    let b = stereo.levels().unwrap();
    assert!((b.lufs - a.lufs - 3.0103).abs() < 0.01);
    assert!((b.rms_db - a.rms_db).abs() < 0.00001);
    assert!((b.rms_db + 16.9897).abs() < 0.01);
}

#[test]
fn loud_right_channel_controls_both_gains_across_blocks_and_flush() {
    let input: Vec<_> = (0..48013)
        .flat_map(|i| {
            let x = if i % 4 < 2 { 1.3 } else { -1.3 };
            [x * 0.125, -x]
        })
        .collect();
    let mut limiter = StereoLimiter::new(48000, -3.);
    let mut out = Vec::new();
    for block in input.chunks(146) {
        out.extend(limiter.process(block).unwrap());
    }
    out.extend(limiter.flush());
    assert_eq!(out.len(), input.len());
    assert!(out.chunks_exact(2).all(|x| x[0] == -x[1] * 0.125));
    assert!(out[5000].abs() > 0.04);
    let mut meter = BusMeter::new(48000, 2).unwrap();
    meter.feed(&out).unwrap();
    assert!(meter.true_peak_db().unwrap() <= -3.0);
    assert!(limiter.flush().is_empty());
}
