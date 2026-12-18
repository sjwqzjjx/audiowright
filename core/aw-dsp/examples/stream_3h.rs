// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 流式内存验收：拼一章 3 小时（1110 句 × 10 s）的合成音频，走完计划 + 两遍母带。
//! 用法：`cargo build --release -p aw-dsp --example stream_3h && /usr/bin/time -l target/release/examples/stream_3h`
//! 看 “maximum resident set size”。

use std::path::Path;

use aw_dsp::{PauseRules, Segment, SegmentKind, WavSource, master_chapter, plan_chapter};

const SR: u32 = 24_000;
const SEGMENT_SECS: u32 = 10;
const SEGMENTS: i64 = 1110;
const BLOCK: usize = 24_000;

/// 10 s 的“说话”：220 Hz 基频，按 3 Hz 起伏，开头结尾各 0.3 s 静音。
fn write_segment_wav(path: &Path) -> Result<(), hound::Error> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    let n = SR * SEGMENT_SECS;
    let quiet = SR * 3 / 10;
    for i in 0..n {
        let t = i as f32 / SR as f32;
        let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
        let v = if i < quiet || i >= n - quiet {
            0.0
        } else {
            0.3 * env * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
        };
        w.write_sample((v * 32767.0) as i16)?;
    }
    w.finalize()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("seg.wav");
    write_segment_wav(&wav)?;
    let segments: Vec<Segment<WavSource>> = (0..SEGMENTS)
        .map(|i| Segment {
            id: i,
            kind: if i % 3 == 0 {
                SegmentKind::Dialogue
            } else {
                SegmentKind::Narration
            },
            para_idx: (i / 4) as u32,
            pause_ms: 0,
            source: Some(WavSource::new(&wav)),
        })
        .collect();
    let plan = plan_chapter(&segments, &PauseRules::default())?;
    let mut stream = master_chapter(&plan, &segments)?;
    let mut total = 0u64;
    let mut peak = 0f32;
    while let Some(block) = stream.next_block(BLOCK)? {
        total += block.len() as u64;
        peak = block.iter().fold(peak, |m, v| m.max(v.abs()));
    }
    println!(
        "samples={total} hours={:.2} measured={:.2} LUFS gain={:.2} dB peak={peak:.4}",
        total as f64 / f64::from(SR) / 3600.0,
        stream.measured_lufs(),
        stream.gain_db()
    );
    Ok(())
}
