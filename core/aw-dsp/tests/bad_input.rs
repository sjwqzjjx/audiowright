// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 坏输入：NaN / Inf 样本、读不出的缓存文件、两遍之间变了的音频。

mod common;

use aw_dsp::{
    DspError, Limiter, MemorySource, PauseRules, SAMPLE_CLAMP, Segment, SegmentKind::*, WavSource,
    master_chapter, measure_chapter, plan_chapter, read_all,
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

// ---------- I2：读缓存出错时带上句子 id ----------

fn write_wav(path: &std::path::Path, bits: u16, n: usize) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: bits,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let amp = (1i32 << (bits - 2)) as f32;
    for v in tone(n, 1000.0, amp, SR) {
        w.write_sample(v as i32).unwrap();
    }
    w.finalize().unwrap();
}

fn wav_seg(id: i64, path: &std::path::Path) -> Segment<WavSource> {
    Segment {
        id,
        kind: Narration,
        para_idx: 0,
        pause_ms: 0,
        source: Some(WavSource::new(path)),
    }
}

/// 第 1 句好，第 2 句由 `bad` 决定；返回 plan_chapter 的错误。
fn plan_error(bad: impl FnOnce(&std::path::Path)) -> DspError {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.wav");
    let broken = dir.path().join("broken.wav");
    write_wav(&good, 16, 24_000);
    bad(&broken);
    let segs = vec![wav_seg(7, &good), wav_seg(42, &broken)];
    plan_chapter(&segs, &PauseRules::default()).unwrap_err()
}

fn assert_segment_error(err: &DspError, id: i64) {
    assert_eq!(err.segment_id(), Some(id), "{err:?}");
    assert!(
        matches!(err, DspError::Segment { segment_id, .. } if *segment_id == id),
        "{err:?}"
    );
    assert!(err.to_string().contains(&format!("第 {id} 句")), "{err}");
}

#[test]
fn missing_cache_file_error_names_segment() {
    let err = plan_error(|_| {});
    assert_segment_error(&err, 42);
    assert!(
        matches!(&err, DspError::Segment { source, .. } if matches!(**source, DspError::Io(_)))
    );
}

#[test]
fn truncated_cache_file_error_names_segment() {
    let err = plan_error(|p| {
        write_wav(p, 16, 24_000);
        let len = std::fs::metadata(p).unwrap().len();
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_len(len / 2).unwrap();
    });
    assert_segment_error(&err, 42);
}

#[test]
fn unsupported_24bit_wav_error_names_segment() {
    let err = plan_error(|p| write_wav(p, 24, 24_000));
    assert_segment_error(&err, 42);
    assert!(matches!(
        &err,
        DspError::Segment { source, .. } if matches!(**source, DspError::UnsupportedWav { bits: 24, .. })
    ));
}

#[test]
fn first_segment_unreadable_error_names_segment() {
    // 第一句还用来取章采样率，这里出错也要带 id
    let segs = vec![wav_seg(5, std::path::Path::new("/nonexistent/a.wav"))];
    let err = plan_chapter(&segs, &PauseRules::default()).unwrap_err();
    assert_segment_error(&err, 5);
}

#[test]
fn cache_deleted_between_passes_error_names_segment() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    write_wav(&a, 16, 24_000);
    write_wav(&b, 16, 24_000);
    let segs = vec![wav_seg(1, &a), wav_seg(2, &b)];
    let plan = plan_chapter(&segs, &PauseRules::default()).unwrap();
    std::fs::remove_file(&b).unwrap();
    let err = measure_chapter(&plan, &segs).unwrap_err();
    assert_segment_error(&err, 2);
}

// ---------- I3：两遍之间音频变了 ----------

/// 用 `before` 做计划，再用 `after` 渲染；返回渲染结果。
fn render_after_change(before: Vec<f32>, after: Vec<f32>) -> Result<f64, DspError> {
    let first = tone(24_000, 1000.0, 0.3, SR);
    let planned = vec![mem_seg(1, first.clone()), mem_seg(2, before)];
    let plan = plan_chapter(&planned, &PauseRules::default()).unwrap();
    let changed = vec![mem_seg(1, first), mem_seg(2, after)];
    measure_chapter(&plan, &changed)
}

#[test]
fn plan_records_source_length_and_fingerprint() {
    let a = tone(24_000, 1000.0, 0.3, SR);
    let mut b = a.clone();
    b[12_000] += 0.01;
    let plan_a = plan_chapter(&[mem_seg(1, a.clone())], &PauseRules::default()).unwrap();
    let plan_b = plan_chapter(&[mem_seg(1, b)], &PauseRules::default()).unwrap();
    assert_eq!(plan_a.items[0].audio.source_len, a.len());
    assert_ne!(
        plan_a.items[0].audio.source_fingerprint,
        plan_b.items[0].audio.source_fingerprint
    );
}

#[test]
fn longer_source_on_second_pass_is_source_changed() {
    let before = tone(24_000, 1000.0, 0.3, SR);
    let after = tone(36_000, 1000.0, 0.3, SR);
    let err = render_after_change(before, after).unwrap_err();
    assert!(
        matches!(err, DspError::SourceChanged { segment_id: 2 }),
        "{err:?}"
    );
}

#[test]
fn same_length_different_content_is_source_changed() {
    let before = tone(24_000, 1000.0, 0.3, SR);
    let after = tone(24_000, 700.0, 0.3, SR);
    let err = render_after_change(before, after).unwrap_err();
    assert!(
        matches!(err, DspError::SourceChanged { segment_id: 2 }),
        "{err:?}"
    );
}

#[test]
fn unchanged_source_renders_fine() {
    let same = tone(24_000, 1000.0, 0.3, SR);
    assert!(render_after_change(same.clone(), same).unwrap().is_finite());
}

#[test]
fn changed_silent_segment_is_source_changed() {
    // 计划时整句静音（empty），之后重渲染出了声音
    let err = render_after_change(vec![0.0; 24_000], tone(24_000, 1000.0, 0.3, SR)).unwrap_err();
    assert!(
        matches!(err, DspError::SourceChanged { segment_id: 2 }),
        "{err:?}"
    );
}
