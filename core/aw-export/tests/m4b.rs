// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use aw_export::{Chapter, ExportError, M4bMeta, write_m4b};
use common::*;

const SAMPLE_RATE: u32 = 24_000;
const SAMPLES_PER_FRAME: u64 = 1024;
/// AAC-LC、24 kHz、单声道的 AudioSpecificConfig
const ASC: [u8; 2] = [0x13, 0x08];

/// 假 AAC 帧：内容是帧序号，长度在 6–13 字节之间变化（模拟可变码率）。
fn frames_for_seconds(seconds: u64) -> Vec<Vec<u8>> {
    let n = (seconds * u64::from(SAMPLE_RATE)).div_ceil(SAMPLES_PER_FRAME) as usize;
    (0..n)
        .map(|i| {
            let mut f = (i as u32).to_be_bytes().to_vec();
            f.extend(std::iter::repeat_n(0xAB, 2 + i % 8));
            f
        })
        .collect()
}

fn chapters(starts_ms: &[u64]) -> Vec<Chapter> {
    starts_ms
        .iter()
        .enumerate()
        .map(|(i, &start_ms)| Chapter {
            title: format!("第{}章", i + 1),
            start_ms,
        })
        .collect()
}

fn meta() -> M4bMeta {
    M4bMeta {
        title: "测试书名".into(),
        author: "作者甲".into(),
        cover: Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9]),
        ..M4bMeta::default()
    }
}

fn write(frames: &[Vec<u8>], chapters: &[Chapter], meta: &M4bMeta) -> Result<Vec<u8>, ExportError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("book.m4b");
    write_m4b(&path, frames, ASC, SAMPLE_RATE, chapters, meta)?;
    Ok(std::fs::read(path).unwrap())
}

fn three_chapter_book() -> Vec<u8> {
    write(
        &frames_for_seconds(180),
        &chapters(&[0, 60_000, 125_000]),
        &meta(),
    )
    .unwrap()
}

#[test]
fn writes_both_chapter_formats() {
    let data = three_chapter_book();
    assert!(
        find(&data, &["moov", "udta", "chpl"]).is_some(),
        "缺少 Nero chpl"
    );
    let traks = find_all(&data, &["moov", "trak"]);
    let audio = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"soun")
        .expect("缺少音频轨");
    let chap = find_in(&data, audio, &["tref", "chap"]).expect("音频轨缺少 tref/chap");
    let text = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"text")
        .expect("缺少章节文本轨");
    let text_id = be_u32(find_in(&data, text, &["tkhd"]).unwrap().body, 12);
    assert_eq!(be_u32(chap.body, 0), text_id, "tref/chap 没有指向章节轨");
}

#[test]
fn chapter_starts_are_preserved() {
    let data = three_chapter_book();
    let chpl = parse_chpl(find(&data, &["moov", "udta", "chpl"]).unwrap().body);
    let starts_ms: Vec<u64> = chpl.iter().map(|(t, _)| t / 10_000).collect();
    assert_eq!(starts_ms, vec![0, 60_000, 125_000]);
    let titles: Vec<&str> = chpl.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(titles, vec!["第1章", "第2章", "第3章"]);
}

#[test]
fn chapter_track_samples_hold_titles_and_durations() {
    let data = three_chapter_book();
    let traks = find_all(&data, &["moov", "trak"]);
    let text = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"text")
        .unwrap();
    let mdhd = find_in(&data, text, &["mdia", "mdhd"]).unwrap();
    let timescale = u64::from(be_u32(mdhd.body, 12));
    // stts：每章一个样本，时长 = 下一章起点 - 本章起点；最后一章到音频结尾
    let stts = find_in(&data, text, &["mdia", "minf", "stbl", "stts"]).unwrap();
    let entries = be_u32(stts.body, 4) as usize;
    let durations_ms: Vec<u64> = (0..entries)
        .flat_map(|i| {
            let count = be_u32(stts.body, 8 + i * 8);
            let delta = u64::from(be_u32(stts.body, 12 + i * 8));
            std::iter::repeat_n(delta * 1000 / timescale, count as usize)
        })
        .collect();
    let total_ms = frames_for_seconds(180).len() as u64 * SAMPLES_PER_FRAME * 1000 / 24_000;
    assert_eq!(durations_ms, vec![60_000, 65_000, total_ms - 125_000]);
    // 第一个样本：2 字节长度 + UTF-8 标题
    let stco = find_in(&data, text, &["mdia", "minf", "stbl", "stco"]).unwrap();
    let off = be_u32(stco.body, 8) as usize;
    let len = u16::from_be_bytes([data[off], data[off + 1]]) as usize;
    assert_eq!(&data[off + 2..off + 2 + len], "第1章".as_bytes());
}

#[test]
fn audio_offsets_point_at_frames() {
    let frames = frames_for_seconds(30);
    let data = write(&frames, &chapters(&[0, 10_000]), &meta()).unwrap();
    let traks = find_all(&data, &["moov", "trak"]);
    let audio = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"soun")
        .unwrap();
    let stbl = |name: &str| find_in(&data, audio, &["mdia", "minf", "stbl", name]).unwrap();
    // stsz 每帧大小
    let stsz = stbl("stsz");
    assert_eq!(be_u32(stsz.body, 8) as usize, frames.len());
    for (i, f) in frames.iter().enumerate().take(20) {
        assert_eq!(be_u32(stsz.body, 12 + i * 4) as usize, f.len());
    }
    // 第一个 chunk 起点就是第 0 帧，之后各帧紧挨着
    let first = be_u32(stbl("stco").body, 8) as usize;
    assert_eq!(&data[first..first + frames[0].len()], frames[0].as_slice());
    let second = first + frames[0].len();
    assert_eq!(
        &data[second..second + frames[1].len()],
        frames[1].as_slice()
    );
    // moov 在 mdat 前面（faststart）
    let top: Vec<[u8; 4]> = children(&data, 0, data.len())
        .iter()
        .map(|a| a.kind)
        .collect();
    let moov = top.iter().position(|k| k == b"moov").unwrap();
    let mdat = top.iter().position(|k| k == b"mdat").unwrap();
    assert!(moov < mdat);
}

#[test]
fn durations_match_frame_count() {
    let frames = frames_for_seconds(30);
    let data = write(&frames, &chapters(&[0]), &meta()).unwrap();
    let mvhd = find(&data, &["moov", "mvhd"]).unwrap();
    let timescale = u64::from(be_u32(mvhd.body, 12));
    let duration = u64::from(be_u32(mvhd.body, 16));
    let expected_ms = frames.len() as u64 * SAMPLES_PER_FRAME * 1000 / 24_000;
    assert_eq!(duration * 1000 / timescale, expected_ms);
}

#[test]
fn esds_carries_audio_specific_config() {
    let data = three_chapter_book();
    let traks = find_all(&data, &["moov", "trak"]);
    let audio = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"soun")
        .unwrap();
    let stsd = find_in(&data, audio, &["mdia", "minf", "stbl", "stsd"]).unwrap();
    let body = stsd.body;
    let asc_at = body
        .windows(3)
        .position(|w| w == [0x05, ASC[0], ASC[1]].as_slice());
    let asc_at = asc_at.or_else(|| body.windows(2).position(|w| w == ASC.as_slice()));
    assert!(asc_at.is_some(), "esds 里找不到 AudioSpecificConfig");
    assert!(body.windows(4).any(|w| w == b"mp4a"));
    assert!(body.windows(4).any(|w| w == b"esds"));
}

#[test]
fn metadata_and_cover() {
    let data = three_chapter_book();
    let ilst = find(&data, &["moov", "udta", "meta", "ilst"]).expect("缺少 ilst");
    let body = ilst.body;
    let contains = |needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
    assert!(contains("测试书名".as_bytes()));
    assert!(contains("作者甲".as_bytes()));
    assert!(contains(b"\xA9nam"));
    assert!(contains(b"\xA9ART"));
    assert!(contains(b"covr"));
    assert!(contains(&[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9]));
}

#[test]
fn without_cover_has_no_covr() {
    let m = M4bMeta {
        cover: None,
        ..meta()
    };
    let data = write(&frames_for_seconds(5), &chapters(&[0]), &m).unwrap();
    let ilst = find(&data, &["moov", "udta", "meta", "ilst"]).unwrap();
    assert!(!ilst.body.windows(4).any(|w| w == b"covr"));
}

#[test]
fn without_chapters_writes_plain_audio() {
    let data = write(&frames_for_seconds(5), &[], &meta()).unwrap();
    assert!(find(&data, &["moov", "udta", "chpl"]).is_none());
    assert_eq!(find_all(&data, &["moov", "trak"]).len(), 1);
}

#[test]
fn rejects_unsorted_chapters() {
    let err = write(
        &frames_for_seconds(10),
        &chapters(&[0, 5000, 3000]),
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, ExportError::ChaptersNotSorted), "{err:?}");
}

#[test]
fn rejects_chapter_past_end() {
    let err = write(
        &frames_for_seconds(10),
        &chapters(&[0, 5000, 10_500]),
        &meta(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ExportError::ChapterOutOfRange { index: 2 }),
        "{err:?}"
    );
}

#[test]
fn rejects_first_chapter_not_at_zero() {
    let err = write(&frames_for_seconds(10), &chapters(&[1000, 5000]), &meta()).unwrap_err();
    assert!(matches!(err, ExportError::FirstChapterNotAtZero), "{err:?}");
}

#[test]
fn rejects_empty_audio() {
    let err = write(&[], &chapters(&[0]), &meta()).unwrap_err();
    assert!(matches!(err, ExportError::EmptyAudio), "{err:?}");
}

#[test]
fn handles_200_chapters() {
    let starts: Vec<u64> = (0..200).map(|i| i * 1000).collect();
    let data = write(&frames_for_seconds(210), &chapters(&starts), &meta()).unwrap();
    let chpl = parse_chpl(find(&data, &["moov", "udta", "chpl"]).unwrap().body);
    assert_eq!(chpl.len(), 200);
}

#[test]
fn rejects_more_than_255_chapters() {
    let starts: Vec<u64> = (0..256).map(|i| i * 1000).collect();
    let err = write(&frames_for_seconds(260), &chapters(&starts), &meta()).unwrap_err();
    assert!(
        matches!(err, ExportError::TooManyChapters { count: 256 }),
        "{err:?}"
    );
}

#[test]
fn long_titles_are_truncated_on_char_boundary() {
    // 100 个汉字 = 300 字节，超过 chpl 的 255 字节上限
    let title = "长".repeat(100);
    let ch = vec![Chapter {
        title: title.clone(),
        start_ms: 0,
    }];
    let data = write(&frames_for_seconds(5), &ch, &meta()).unwrap();
    let chpl = parse_chpl(find(&data, &["moov", "udta", "chpl"]).unwrap().body);
    assert_eq!(chpl[0].1, "长".repeat(85)); // 85 × 3 = 255 字节
}
