// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 3 小时章的流式内存测试。很慢，默认忽略：
//! `cargo test -p aw-dsp --release --test stream_memory -- --ignored`

use aw_dsp::{PauseRules, Segment, SegmentKind, WavSource, master_chapter, plan_chapter};

const SR: u32 = 24_000;
const LIMIT_BYTES: i64 = 100 * 1024 * 1024;

/// 进程峰值常驻内存（字节；macOS 的 ru_maxrss 单位就是字节）。
fn max_rss_bytes() -> i64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage 只写入我们提供的结构体
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    assert_eq!(rc, 0);
    usage.ru_maxrss as i64
}

#[test]
#[ignore = "3 小时合成音频，release 下约半分钟"]
fn three_hour_chapter_streams_in_bounded_memory() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("seg.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    for i in 0..SR * 10 {
        let t = i as f32 / SR as f32;
        let v = 0.3 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
        w.write_sample((v * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
    let segments: Vec<Segment<WavSource>> = (0..1080)
        .map(|i| Segment {
            id: i,
            kind: SegmentKind::Narration,
            para_idx: (i / 4) as u32,
            pause_ms: 0,
            source: Some(WavSource::new(&wav)),
        })
        .collect();

    let before = max_rss_bytes();
    let plan = plan_chapter(&segments, &PauseRules::default()).unwrap();
    let mut stream = master_chapter(&plan, &segments).unwrap();
    let mut total = 0u64;
    while let Some(block) = stream.next_block(SR as usize).unwrap() {
        total += block.len() as u64;
    }
    let growth = max_rss_bytes() - before;
    assert_eq!(total, plan.total_samples);
    assert!(total >= u64::from(SR) * 3 * 3600, "不足 3 小时：{total}");
    assert!(
        growth < LIMIT_BYTES,
        "峰值内存增长 {} MB",
        growth / 1024 / 1024
    );
    eprintln!("3 小时章：峰值内存增长 {} KB", growth / 1024);
}
