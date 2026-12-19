// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 3b 用到的流操作：持有 Arc 的流、跳转、可取消测量、块大小无关。

mod common;

use std::cell::Cell;
use std::sync::Arc;

use aw_dsp::{
    DspError, MasteredStream, MemorySource, PauseRules, SampleReader, Segment, SegmentKind,
    SegmentSource, master_chapter, measure_chapter, measure_chapter_cancellable, plan_chapter,
};
use common::{SR, collect, pause, seg};

fn chapter() -> Vec<Segment<MemorySource>> {
    vec![
        seg(1, SegmentKind::Heading, 0, 0.8, 0.3),
        seg(2, SegmentKind::Narration, 1, 1.2, 0.5),
        seg(3, SegmentKind::Dialogue, 1, 0.3, 0.9),
        pause(4, 1, 700),
        seg(5, SegmentKind::Narration, 2, 1.5, 0.2),
    ]
}

fn mastered_all(segs: &[Segment<MemorySource>], block: usize) -> Vec<f32> {
    let plan = plan_chapter(segs, &PauseRules::default()).unwrap();
    let mut s = master_chapter(&plan, segs).unwrap();
    collect(|n| s.next_block(n).unwrap(), block)
}

fn owned(segs: Vec<Segment<MemorySource>>) -> MasteredStream<'static, MemorySource> {
    let plan = Arc::new(plan_chapter(&segs, &PauseRules::default()).unwrap());
    let measured = measure_chapter(&plan, &segs).unwrap();
    MasteredStream::owned(plan, Arc::from(segs), measured)
}

#[test]
fn owned_stream_matches_borrowed() {
    let expected = mastered_all(&chapter(), SR as usize);
    let mut s = owned(chapter());
    let got = collect(|n| s.next_block(n).unwrap(), SR as usize);
    assert_eq!(got.len(), expected.len());
    assert!(
        got.iter()
            .zip(&expected)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
}

#[test]
fn block_size_does_not_change_output() {
    let a = mastered_all(&chapter(), SR as usize);
    let b = mastered_all(&chapter(), SR as usize * 20);
    let c = mastered_all(&chapter(), 997);
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
    assert!(a.iter().zip(&c).all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn skip_to_equals_tail_of_full_output_in_silence() {
    let full = mastered_all(&chapter(), SR as usize);
    // 章首 1500 ms 停顿中间
    let k = (SR as u64) * 7 / 10;
    let mut s = owned(chapter());
    s.skip_to(k).unwrap();
    assert_eq!(s.position(), k);
    let got = collect(|n| s.next_block(n).unwrap(), 5000);
    assert_eq!(got.len() as u64, full.len() as u64 - k);
    assert!(
        got.iter()
            .zip(&full[k as usize..])
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
}

#[test]
fn skip_into_segment_gives_right_length() {
    let full = mastered_all(&chapter(), SR as usize);
    let plan = plan_chapter(&chapter(), &PauseRules::default()).unwrap();
    let mid =
        plan.items[1].lead_silence + plan.items[0].audio_len + plan.items[0].lead_silence + 100;
    let mut s = owned(chapter());
    s.skip_to(mid).unwrap();
    let got = collect(|n| s.next_block(n).unwrap(), 4096);
    assert_eq!(got.len() as u64, full.len() as u64 - mid);
    assert!(got.iter().all(|v| v.is_finite()));
}

/// 计数被打开几次的来源。
struct Counting<'c> {
    inner: MemorySource,
    opens: &'c Cell<u32>,
}

impl SegmentSource for Counting<'_> {
    fn open(&self) -> Result<Box<dyn SampleReader + '_>, DspError> {
        self.opens.set(self.opens.get() + 1);
        self.inner.open()
    }
}

#[test]
fn skip_does_not_read_skipped_segments() {
    let opens: Vec<Cell<u32>> = (0..5).map(|_| Cell::new(0)).collect();
    let segs: Vec<Segment<Counting>> = chapter()
        .into_iter()
        .zip(&opens)
        .map(|(s, c)| Segment {
            id: s.id,
            kind: s.kind,
            para_idx: s.para_idx,
            pause_ms: s.pause_ms,
            source: s.source.map(|inner| Counting { inner, opens: c }),
        })
        .collect();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let before: Vec<u32> = opens.iter().map(Cell::get).collect();
    // 跳到最后一句的前导停顿里
    let last = plan.items.last().unwrap();
    let target = plan.total_samples - plan.tail_silence - last.audio_len - 10;
    let mut s = MasteredStream::with_measured(&plan, &segs, -20.0);
    s.skip_to(target).unwrap();
    while s.next_block(4096).unwrap().is_some() {}
    let after: Vec<u32> = opens.iter().map(Cell::get).collect();
    // 前三句一次都没读；最后一句读了一次
    for i in [0, 1, 2] {
        assert_eq!(after[i], before[i], "第 {i} 句被读了");
    }
    assert_eq!(after[4], before[4] + 1);
}

#[test]
fn measure_cancellable_stops() {
    let segs = chapter();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let err = measure_chapter_cancellable(&plan, &segs, &|| true).unwrap_err();
    assert!(matches!(err, DspError::Cancelled), "{err:?}");
    let ok = measure_chapter_cancellable(&plan, &segs, &|| false).unwrap();
    assert_eq!(
        ok.to_bits(),
        measure_chapter(&plan, &segs).unwrap().to_bits()
    );
}

#[test]
fn plan_with_analyzer_equals_plan() {
    let segs = chapter();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let mut calls = 0;
    let with = aw_dsp::plan_chapter_with(&segs, &PauseRules::default(), &mut |s, src, rate| {
        calls += 1;
        aw_dsp::analyze_segment(s.id, src, rate)
    })
    .unwrap();
    assert_eq!(plan, with);
    assert_eq!(calls, 4, "只分析有声句");
}

#[test]
fn chapter_meter_in_pieces_equals_full_measure() {
    let segs = chapter();
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    let full = measure_chapter(&plan, &segs).unwrap();
    let mut m = aw_dsp::ChapterMeter::new(SR).unwrap();
    let third = plan.total_samples / 3;
    m.feed_to(&plan, &segs, third).unwrap();
    assert_eq!(m.fed(), third);
    m.feed_to(&plan, &segs, third).unwrap();
    m.feed_to(&plan, &segs, plan.total_samples + 1000).unwrap();
    assert_eq!(m.fed(), plan.total_samples);
    assert!(
        (m.lufs().unwrap() - full).abs() < 1e-9,
        "{} vs {full}",
        m.lufs().unwrap()
    );
}

#[test]
fn skip_into_audio_fades_in() {
    let plan = plan_chapter(&chapter(), &PauseRules::default()).unwrap();
    // 第二句音频中间，1 kHz 正弦在这里不过零
    let mid =
        plan.items[0].lead_silence + plan.items[0].audio_len + plan.items[1].lead_silence + 2404;
    let mut s = owned(chapter());
    s.skip_to(mid).unwrap();
    let got = collect(|n| s.next_block(n).unwrap(), 4096);
    let fade = (SR * aw_dsp::FADE_MS / 1000) as usize;
    assert_eq!(got[0], 0.0, "起点必须从 0 开始");
    for (i, v) in got[..fade].iter().enumerate() {
        assert!(
            v.abs() <= i as f32 / fade as f32 + 1e-6,
            "第 {i} 个样本 {v}"
        );
    }
    // 淡入之后有声音
    assert!(got[fade..fade * 2].iter().any(|v| v.abs() > 0.1));
}

#[test]
fn skip_into_silence_does_not_fade() {
    // 停顿里起步与连续输出逐位相同（已有测试），这里再核对停顿末尾跳入后句首不受影响
    let full = mastered_all(&chapter(), SR as usize);
    let plan = plan_chapter(&chapter(), &PauseRules::default()).unwrap();
    let k = plan.items[0].lead_silence - 10;
    let mut s = owned(chapter());
    s.skip_to(k).unwrap();
    let got = collect(|n| s.next_block(n).unwrap(), 4096);
    assert!(
        got.iter()
            .zip(&full[k as usize..])
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
}
