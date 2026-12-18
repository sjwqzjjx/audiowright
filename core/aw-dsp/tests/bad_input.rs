// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 坏输入：NaN / Inf 样本、读不出的缓存文件、两遍之间变了的音频。

mod common;

use aw_dsp::{
    Limiter, MemorySource, PauseRules, SAMPLE_CLAMP, Segment, SegmentKind::*, master_chapter,
    plan_chapter, read_all,
};
use common::*;

fn mem_seg(id: i64, samples: Vec<f32>) -> Segment<MemorySource> {
    Segment {
        id,
        kind: Narration,
        para_idx: 0,
        pause_ms: 0,
        source: Some(MemorySource::new(SR, samples)),
    }
}

fn mastered(segs: &[Segment<MemorySource>]) -> (aw_dsp::ChapterPlan, Vec<f32>) {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let mut m = master_chapter(&plan, segs).unwrap();
    let out = collect(|n| m.next_block(n).unwrap(), 4096);
    (plan, out)
}

// ---------- I1：非有限样本 ----------

#[test]
fn read_all_zeroes_non_finite_and_clamps_huge_samples() {
    let src = MemorySource::new(
        SR,
        vec![
            0.1,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e30,
            -7.0,
            0.2,
        ],
    );
    let audio = read_all(&src).unwrap();
    assert_eq!(audio.sample_rate, SR);
    assert_eq!(
        audio.samples,
        vec![0.1, 0.0, 0.0, 0.0, SAMPLE_CLAMP, -SAMPLE_CLAMP, 0.2]
    );
    assert_eq!(audio.repaired, 5);
}

#[test]
fn non_finite_samples_do_not_break_chapter_loudness() {
    let clean = tone(48_000, 1000.0, 0.2, SR);
    let mut dirty = clean.clone();
    let mut zeroed = clean.clone();
    for (i, v) in [
        (10_000, f32::NAN),
        (20_000, f32::INFINITY),
        (30_000, f32::NEG_INFINITY),
    ] {
        dirty[i] = v;
        zeroed[i] = 0.0;
    }
    let (plan_d, out_d) = mastered(&[mem_seg(1, clean.clone()), mem_seg(2, dirty)]);
    let (plan_r, out_r) = mastered(&[mem_seg(1, clean), mem_seg(2, zeroed)]);

    let gains =
        |p: &aw_dsp::ChapterPlan| p.items.iter().map(|i| i.audio.gain_db).collect::<Vec<_>>();
    assert_eq!(gains(&plan_d), gains(&plan_r));
    assert!(gains(&plan_d).iter().all(|g| g.is_finite() && *g != 0.0));
    assert!(out_d.iter().all(|v| v.is_finite()));
    assert_eq!(out_d.len(), out_r.len());
    assert!(
        out_d
            .iter()
            .zip(&out_r)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );

    assert_eq!(plan_d.warnings.len(), 1, "{:?}", plan_d.warnings);
    assert!(
        plan_d.warnings[0].contains("第 2 句"),
        "{:?}",
        plan_d.warnings
    );
    assert!(plan_d.warnings[0].contains("3 个"), "{:?}", plan_d.warnings);
    assert!(plan_r.warnings.is_empty());
}

#[test]
fn limiter_never_outputs_non_finite() {
    let mut lim = Limiter::new(SR);
    let mut input = vec![0.3; 1000];
    input[100] = f32::NAN;
    input[200] = f32::INFINITY;
    input[300] = f32::NEG_INFINITY;
    let mut out = lim.process(&input);
    out.extend(lim.flush());
    assert_eq!(out.len(), input.len());
    assert!(out.iter().all(|v| v.is_finite()), "限幅器输出里有非有限值");
}
