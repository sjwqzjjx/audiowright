// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

#![allow(dead_code)]

use aw_dsp::{ChapterPlan, MemorySource, PreMasterStream, Segment, SegmentKind};

pub const SR: u32 = 24_000;

pub fn tone(n: usize, freq: f32, amp: f32, rate: u32) -> Vec<f32> {
    (0..n)
        .map(|i| amp * (i as f32 * 2.0 * std::f32::consts::PI * freq / rate as f32).sin())
        .collect()
}

/// 1 kHz 正弦句子（从 0 相位开始，裁剪不会动它）。
pub fn seg(id: i64, kind: SegmentKind, para: u32, secs: f32, amp: f32) -> Segment<MemorySource> {
    let n = (secs * SR as f32) as usize;
    Segment {
        id,
        kind,
        para_idx: para,
        pause_ms: 0,
        source: Some(MemorySource::new(SR, tone(n, 1000.0, amp, SR))),
    }
}

pub fn pause(id: i64, para: u32, ms: u32) -> Segment<MemorySource> {
    Segment {
        id,
        kind: SegmentKind::Pause,
        para_idx: para,
        pause_ms: ms,
        source: None,
    }
}

pub fn collect(mut stream: impl FnMut(usize) -> Option<Vec<f32>>, block: usize) -> Vec<f32> {
    let mut out = Vec::new();
    while let Some(b) = stream(block) {
        assert!(!b.is_empty() && b.len() <= block);
        out.extend(b);
    }
    out
}

pub fn premaster(plan: &ChapterPlan, segs: &[Segment<MemorySource>], block: usize) -> Vec<f32> {
    let mut s = PreMasterStream::new(plan, segs);
    collect(|n| s.next_block(n).unwrap(), block)
}
