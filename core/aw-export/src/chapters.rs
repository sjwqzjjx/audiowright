// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 两种章节格式：Nero `chpl`（`udta` 里）和 QuickTime 章节文本轨（音频轨用 `tref/chap` 指向它）。
//! Apple 的播放器读后者，很多第三方播放器读前者，所以两种都写。

use crate::mp4::{
    atom, container, dinf, full_atom, hdlr, mdhd, single_chunk_tables, stts, tkhd, u32_len,
};

/// chpl 里章节数和标题长度都只占 1 个字节。
pub(crate) const MAX_CHAPTERS: usize = 255;
const MAX_TITLE_BYTES: usize = 255;
/// chpl 的时间单位是 100 纳秒。
const CHPL_UNITS_PER_SECOND: u128 = 10_000_000;

/// 截断到不超过 255 字节，并且不切断 UTF-8 字符。
pub(crate) fn truncate_title(title: &str) -> &str {
    if title.len() <= MAX_TITLE_BYTES {
        return title;
    }
    let end = (0..=MAX_TITLE_BYTES)
        .rev()
        .find(|&i| title.is_char_boundary(i))
        .unwrap_or(0);
    &title[..end]
}

/// 章节文本轨使用 PCM 帧时钟。旧毫秒接口仍用 1000 Hz。
pub(crate) struct ChapterSpan<'a> {
    pub title: &'a str,
    pub timescale: u32,
    pub start: u64,
    pub duration: u32,
}

pub(crate) fn chpl(spans: &[ChapterSpan]) -> Vec<u8> {
    let mut b = vec![0; 4]; // 保留
    b.push(u8::try_from(spans.len()).expect("章节数已校验 <= 255"));
    for s in spans {
        let scale = u128::from(s.timescale);
        let ticks = (u128::from(s.start) * CHPL_UNITS_PER_SECOND + scale / 2) / scale;
        b.extend_from_slice(&(ticks as u64).to_be_bytes());
        b.push(u8::try_from(s.title.len()).expect("标题已截断到 255 字节"));
        b.extend_from_slice(s.title.as_bytes());
    }
    full_atom(b"chpl", 1, 0, &b)
}

/// 章节轨的每个样本：2 字节长度 + UTF-8 标题 + `encd` atom（声明 UTF-8）。
pub(crate) fn text_samples(spans: &[ChapterSpan]) -> Vec<Vec<u8>> {
    const ENCD_UTF8: [u8; 12] = [0, 0, 0, 0x0C, b'e', b'n', b'c', b'd', 0, 0, 0x01, 0];
    spans
        .iter()
        .map(|s| {
            let len = u16::try_from(s.title.len()).expect("标题已截断到 255 字节");
            let mut sample = len.to_be_bytes().to_vec();
            sample.extend_from_slice(s.title.as_bytes());
            sample.extend_from_slice(&ENCD_UTF8);
            sample
        })
        .collect()
}

/// QuickTime 章节文本轨（禁用状态，只给播放器读章节用）。
pub(crate) fn text_trak(
    track_id: u32,
    spans: &[ChapterSpan],
    sample_sizes: &[u32],
    data_offset: u32,
    duration_ms: u32,
) -> Vec<u8> {
    let durations: Vec<u32> = spans.iter().map(|s| s.duration).collect();
    let duration = durations.iter().copied().map(u64::from).sum();
    let mut stbl = vec![text_stsd(), stts(&durations)];
    stbl.extend(single_chunk_tables(sample_sizes, data_offset));
    let minf = container(b"minf", &[gmhd(), dinf(), container(b"stbl", &stbl)]);
    let mdia = container(
        b"mdia",
        &[
            mdhd(spans[0].timescale, duration),
            hdlr(b"text", "SubtitleHandler"),
            minf,
        ],
    );
    container(b"trak", &[tkhd(track_id, duration_ms, false, false), mdia])
}

/// 通用媒体头，字节和 ffmpeg 输出一致。
fn gmhd() -> Vec<u8> {
    const GMIN: [u8; 16] = [0, 0, 0, 0, 0, 0x40, 0x80, 0, 0x80, 0, 0x80, 0, 0, 0, 0, 0];
    let mut text = vec![0, 1, 0, 0];
    text.extend_from_slice(&[0; 12]);
    text.extend_from_slice(&[0, 1, 0, 0]);
    text.extend_from_slice(&[0; 12]);
    text.extend_from_slice(&[0x40, 0, 0, 0]);
    container(b"gmhd", &[atom(b"gmin", &GMIN), atom(b"text", &text)])
}

/// 文本样本描述，字节和 ffmpeg 输出一致（共 51 字节）。
fn text_stsd() -> Vec<u8> {
    let entry: Vec<u8> = [
        &[0, 0, 0, 0, 0, 0, 0, 1][..], // 保留 6 字节 + data_reference_index
        &[0, 0, 0, 1],                 // displayFlags
        &[0, 0],                       // 水平、垂直对齐
        &[0; 4],                       // 背景色
        &[0; 8],                       // 默认文本框
        &[0; 4],                       // startChar、endChar
        &[0, 1],                       // fontID
        &[0, 0],                       // 字体样式、字号
        &[0; 4],                       // 前景色
        &[0, 0, 0, 0x0D, b'f', b't', b'a', b'b', 0, 1, 0, 1, 0], // 字体表：1 项，ID 1，名字为空
    ]
    .concat();
    let mut body = 1u32.to_be_bytes().to_vec();
    body.extend_from_slice(&atom(b"text", &entry));
    full_atom(b"stsd", 0, 0, &body)
}

pub(crate) fn sample_sizes(samples: &[Vec<u8>]) -> Vec<u32> {
    samples.iter().map(|s| u32_len(s.len())).collect()
}
