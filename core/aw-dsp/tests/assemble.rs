// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use aw_dsp::{
    DspError, MemorySource, PauseRules, Segment, SegmentKind::*, measure_lufs, plan_chapter,
};
use common::*;

fn spans(plan: &aw_dsp::ChapterPlan) -> Vec<(i64, u64, u64)> {
    plan.timeline
        .iter()
        .map(|t| (t.segment_id, t.start_ms, t.end_ms))
        .collect()
}

#[test]
fn pauses_follow_rules_in_timeline() {
    let segs = vec![
        seg(1, Heading, 0, 1.0, 0.3),
        seg(2, Narration, 1, 1.0, 0.3),
        seg(3, Dialogue, 1, 1.0, 0.3),
        seg(4, Dialogue, 1, 1.0, 0.3),
        seg(5, Narration, 2, 1.0, 0.3),
    ];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert_eq!(plan.sample_rate, SR);
    assert_eq!(
        spans(&plan),
        vec![
            (1, 1500, 2500),
            (2, 3500, 4500),
            (3, 4750, 5750),
            (4, 5870, 6870),
            (5, 7470, 8470),
        ]
    );
    assert_eq!(plan.total_samples, 9970 * 24);
}

#[test]
fn pause_segment_replaces_default_gap() {
    let segs = vec![
        seg(1, Narration, 0, 1.0, 0.3),
        pause(2, 0, 2000),
        pause(3, 0, 500),
        seg(4, Narration, 0, 1.0, 0.3),
        pause(5, 0, 300),
    ];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert_eq!(
        spans(&plan),
        vec![
            (1, 1500, 2500),
            (2, 2500, 4500),
            (3, 4500, 5000),
            (4, 5000, 6000),
            (5, 6000, 6300),
        ]
    );
    assert_eq!(plan.total_samples, 6300 * 24);
}

#[test]
fn not_ready_lists_first_ten() {
    let mut segs: Vec<Segment<MemorySource>> =
        (0..14).map(|i| seg(i, Narration, 0, 0.1, 0.3)).collect();
    for s in segs.iter_mut().skip(2) {
        s.source = None;
    }
    match plan_chapter(&segs, &PauseRules::default()) {
        Err(DspError::NotReady { ids, total }) => {
            assert_eq!(total, 12);
            assert_eq!(ids, (2..12).collect::<Vec<i64>>());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_segment_becomes_200ms_and_warns() {
    let mut segs = vec![
        seg(1, Narration, 0, 1.0, 0.3),
        seg(2, Narration, 0, 1.0, 0.3),
    ];
    segs[1].source = Some(MemorySource::new(SR, vec![0.0; 48_000]));
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert_eq!(spans(&plan)[1], (2, 2620, 2820));
    assert_eq!(plan.warnings.len(), 1);
    assert!(plan.warnings[0].contains('2'), "{:?}", plan.warnings);
    let pcm = premaster(&plan, &segs, 4096);
    let empty = &pcm[2620 * 24..2820 * 24];
    assert!(empty.iter().all(|&v| v == 0.0));
}

#[test]
fn trims_silence_in_layout() {
    let audio = [
        vec![0.0; 12_000],
        tone(24_000, 1000.0, 0.3, SR),
        vec![0.0; 12_000],
    ]
    .concat();
    let segs = vec![Segment {
        id: 9,
        kind: Narration,
        para_idx: 0,
        pause_ms: 0,
        source: Some(MemorySource::new(SR, audio)),
    }];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    // 1 s 有声 + 首尾各 30 ms 余量
    assert_eq!(spans(&plan), vec![(9, 1500, 2560)]);
}

#[test]
fn fades_have_no_clicks() {
    // 余弦从满幅开始：不淡入的话第一个样本会从 0 跳到振幅
    let cos: Vec<f32> = (0..24_000)
        .map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * 200.0 / SR as f32).cos())
        .collect();
    let segs: Vec<Segment<MemorySource>> = (0..3)
        .map(|i| Segment {
            id: i,
            kind: Narration,
            para_idx: 0,
            pause_ms: 0,
            source: Some(MemorySource::new(SR, cos.clone())),
        })
        .collect();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let pcm = premaster(&plan, &segs, 1000);
    let max_step = pcm
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(max_step < 0.05, "最大相邻差 {max_step}");
    for t in &plan.timeline {
        let start = (t.start_ms * 24) as usize;
        assert_eq!(pcm[start], 0.0, "句 {} 起点不是 0", t.segment_id);
    }
}

#[test]
fn timeline_monotonic_and_matches_total() {
    let segs: Vec<Segment<MemorySource>> = (0..20)
        .map(|i| {
            seg(
                i,
                if i % 3 == 0 { Dialogue } else { Narration },
                (i / 4) as u32,
                0.37,
                0.2,
            )
        })
        .collect();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert!(
        plan.timeline
            .windows(2)
            .all(|w| w[0].end_ms <= w[1].start_ms)
    );
    assert!(plan.timeline.iter().all(|t| t.start_ms <= t.end_ms));
    let total_ms = plan.total_samples * 1000 / u64::from(SR);
    assert_eq!(total_ms - plan.timeline.last().unwrap().end_ms, 1500);
}

#[test]
fn resamples_mismatched_rate() {
    let mut segs = vec![
        seg(1, Narration, 0, 1.0, 0.3),
        seg(2, Narration, 0, 1.0, 0.3),
    ];
    segs[1].source = Some(MemorySource::new(48_000, tone(48_000, 1000.0, 0.3, 48_000)));
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert_eq!(plan.sample_rate, aw_dsp::PROJECT_RATE);
    assert_eq!(plan.items[0].audio.source_rate, SR);
    assert_eq!(plan.items[1].audio.source_rate, 48_000);
    assert_eq!(spans(&plan)[1], (2, 2620, 3620));
    assert_eq!(
        premaster(&plan, &segs, 777).len() as u64,
        plan.total_samples
    );
}

#[test]
fn stream_total_equals_plan_total_for_any_block_size() {
    let segs = vec![seg(1, Heading, 0, 0.8, 0.3), seg(2, Narration, 1, 1.3, 0.1)];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let a = premaster(&plan, &segs, 100);
    let b = premaster(&plan, &segs, 24_000);
    assert_eq!(a.len() as u64, plan.total_samples);
    assert_eq!(a, b);
}

#[test]
fn all_silent_chapter_renders_silence() {
    let segs = vec![pause(1, 0, 400), pause(2, 0, 100)];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    assert_eq!(plan.total_samples, 500 * 24);
    let pcm = premaster(&plan, &segs, 1000);
    assert!(pcm.iter().all(|&v| v == 0.0));
    let empty: Vec<Segment<MemorySource>> = vec![];
    let plan = plan_chapter(&empty, &PauseRules::default()).unwrap();
    assert!(plan.timeline.is_empty());
}

#[test]
fn segment_loudness_is_normalized_to_minus_20() {
    let segs = vec![
        seg(1, Narration, 0, 2.0, 0.05),
        seg(2, Narration, 0, 2.0, 0.5),
    ];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let pcm = premaster(&plan, &segs, 4096);
    for t in &plan.timeline {
        let s = &pcm[(t.start_ms * 24) as usize..(t.end_ms * 24) as usize];
        let lufs = measure_lufs(s, SR).unwrap();
        assert!((lufs - -20.0).abs() < 0.5, "句 {}：{lufs}", t.segment_id);
    }
}

#[test]
fn short_segments_use_median_gain() {
    let segs = vec![
        seg(1, Narration, 0, 1.0, 0.1),
        seg(2, Narration, 0, 1.0, 0.2),
        seg(3, Narration, 0, 1.0, 0.4),
        seg(4, Narration, 0, 0.3, 0.9),
    ];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let gains: Vec<f64> = plan.items.iter().map(|i| i.audio.gain_db).collect();
    assert!((gains[3] - gains[1]).abs() < 1e-9, "{gains:?}");
    assert!(gains[0] > gains[1] && gains[1] > gains[2]);
}

#[test]
fn fractional_source_frames_do_not_accumulate_rounding_error() {
    let src = MemorySource::new(44_100, tone(4_415, 440.0, 0.25, 44_100));
    let segs: Vec<_> = (0..7)
        .map(|id| Segment {
            id,
            kind: Narration,
            para_idx: 0,
            pause_ms: 0,
            source: Some(src.clone()),
        })
        .collect();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    for (i, e) in plan.timeline.iter().enumerate() {
        let n = i as u64;
        let start = 72_000 + n * 5760 + (4415 * n * 160 + 73) / 147;
        assert_eq!(e.start_frame, start);
        assert_eq!(
            e.end_frame,
            72_000 + n * 5760 + (4415 * (n + 1) * 160 + 73) / 147
        );
    }
    assert_eq!(premaster(&plan, &segs, 997).len() as u64, plan.total_frames);
}

/// 不分配几十小时的 PCM，重复使用同一份已分析素材，核对超过 32 位的帧定位。
#[test]
fn long_timeline_keeps_frame_precision_beyond_u32() {
    let src = MemorySource::new(44_100, vec![]);
    let segs: Vec<_> = (0..100_000)
        .map(|id| Segment {
            id,
            kind: Narration,
            para_idx: 0,
            pause_ms: 0,
            source: Some(src.clone()),
        })
        .collect();
    let one = MemorySource::new(44_100, tone(44_105, 440.0, 0.25, 44_100));
    let analysis = aw_dsp::analyze_segment(0, &one, 48_000).unwrap();
    let plan = aw_dsp::plan_chapter_with(&segs, &PauseRules::default(), &mut |_, _, _| {
        Ok(analysis.clone())
    })
    .unwrap();
    let expected = 72_000 + 99_999 * 5_760 + (44_105_u64 * 100_000 * 160 + 73) / 147;
    assert!(expected > u64::from(u32::MAX));
    assert_eq!(plan.timeline.last().unwrap().end_frame, expected);
    assert_eq!(plan.total_frames, expected + 72_000);
    assert_eq!(plan.timeline.last().unwrap().end_ms, expected / 48);
}
