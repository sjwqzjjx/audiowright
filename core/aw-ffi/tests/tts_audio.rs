// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_ffi::TtsAudio;

#[test]
fn samples_round_trip_through_bytes() {
    let samples = [0.0_f32, 1.0, -1.0, 0.5, f32::MIN_POSITIVE];
    let audio = TtsAudio::from_samples(24_000, "fake-model", &samples);
    assert_eq!(audio.pcm_f32le.len(), samples.len() * 4);
    assert_eq!(audio.samples(), samples);
}

#[test]
fn bytes_are_little_endian() {
    let audio = TtsAudio::from_samples(24_000, "fake-model", &[1.0]);
    assert_eq!(audio.pcm_f32le, 1.0_f32.to_le_bytes());
}

#[test]
fn trailing_partial_sample_is_ignored() {
    let mut audio = TtsAudio::from_samples(24_000, "fake-model", &[0.25, 0.5]);
    audio.pcm_f32le.push(0xFF);
    assert_eq!(audio.sample_count(), 2);
    assert_eq!(audio.samples(), [0.25, 0.5]);
}

#[test]
fn duration_ms_from_sample_count() {
    let audio = TtsAudio::from_samples(24_000, "fake-model", &vec![0.0; 36_000]);
    assert_eq!(audio.duration_ms(), 1_500);
}

#[test]
fn zero_sample_rate_has_zero_duration() {
    let audio = TtsAudio::from_samples(0, "fake-model", &[0.0; 10]);
    assert_eq!(audio.duration_ms(), 0);
}

#[test]
fn tts_audio_keeps_model_id() {
    let audio = TtsAudio::from_samples(24_000, "qwen3-tts-0.6b", &[0.0, 0.1]);
    assert_eq!(audio.model_id, "qwen3-tts-0.6b");
    assert!(format!("{audio:?}").contains("qwen3-tts-0.6b"));
}
