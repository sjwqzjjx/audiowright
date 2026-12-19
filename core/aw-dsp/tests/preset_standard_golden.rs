// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 标准预设 = M1 母带：输出逐位不变。哈希是在加预设之前的代码上算出来的。

mod common;

use aw_dsp::{MemorySource, PauseRules, Segment, SegmentKind::*, master_chapter, plan_chapter};
use common::*;

/// FNV-1a 64 位，按样本的位模式。
fn hash(samples: &[f32]) -> u64 {
    samples.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, v| {
        v.to_bits()
            .to_le_bytes()
            .iter()
            .fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
    })
}

/// 有轻有响、有尖峰（会触发限幅器）的一章。
fn chapter() -> Vec<Segment<MemorySource>> {
    let mut segs: Vec<Segment<MemorySource>> = (0..10)
        .map(|i| {
            seg(
                i,
                if i % 2 == 0 { Narration } else { Dialogue },
                (i / 3) as u32,
                1.2,
                0.03 + 0.05 * i as f32,
            )
        })
        .collect();
    let mut spiky = tone(24_000, 300.0, 0.05, SR);
    for i in (500..24_000).step_by(2001) {
        spiky[i] = 0.98;
        spiky[i + 1] = -0.98;
    }
    segs.push(Segment {
        id: 99,
        kind: Narration,
        para_idx: 9,
        pause_ms: 0,
        source: Some(MemorySource::new(SR, spiky)),
    });
    segs.push(pause(100, 9, 400));
    segs
}

fn standard_output() -> Vec<f32> {
    let segs = chapter();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let mut m = master_chapter(&plan, &segs).unwrap();
    collect(|n| m.next_block(n).unwrap(), 4096)
}

#[test]
fn standard_master_is_bit_identical_to_m1() {
    let out = standard_output();
    assert_eq!((out.len(), hash(&out)), (GOLDEN_LEN, GOLDEN_HASH));
}

const GOLDEN_LEN: usize = 451_200;
const GOLDEN_HASH: u64 = 6_081_291_265_163_177_116;
