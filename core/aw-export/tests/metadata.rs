// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! M2 §11-4：书名、作者、朗读者、年份、类型、简介、封面写进 iTunes 元数据；cue 表。

mod common;

use aw_export::{
    Chapter, CoverFormat, Gapless, M4bMeta, M4bWriter, cover_format, format_cue, write_m4b,
};
use common::*;

const SAMPLE_RATE: u32 = 24_000;
const ASC: [u8; 2] = [0x13, 0x08];
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 9, 9, 9];

fn frames(n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|i| vec![(i % 251) as u8; 9]).collect()
}

fn full_meta(cover: &[u8]) -> M4bMeta {
    M4bMeta {
        title: "雪中行".into(),
        author: "作者甲".into(),
        narrator: "朗读者乙".into(),
        year: "2026".into(),
        genre: "武侠".into(),
        description: "一段简介。".repeat(80),
        cover: Some(cover.to_vec()),
    }
}

fn write(meta: &M4bMeta) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.m4b");
    let chapters = [
        Chapter {
            title: "第一章".into(),
            start_ms: 0,
        },
        Chapter {
            title: "第二章".into(),
            start_ms: 2_000,
        },
    ];
    write_m4b(&path, &frames(100), ASC, SAMPLE_RATE, &chapters, meta).unwrap();
    std::fs::read(path).unwrap()
}

/// ilst 里某一项的 (data 类型, 内容)。
fn item<'a>(data: &'a [u8], key: &[u8; 4]) -> Option<(u32, &'a [u8])> {
    let ilst = find(data, &["moov", "udta", "meta", "ilst"]).expect("缺少 ilst");
    let entry = children(data, ilst.offset, ilst.offset + ilst.body.len())
        .into_iter()
        .find(|a| &a.kind == key)?;
    let d = children(data, entry.offset, entry.offset + entry.body.len())
        .into_iter()
        .find(|a| &a.kind == b"data")?;
    Some((be_u32(d.body, 0), &d.body[8..]))
}

fn text(data: &[u8], key: &[u8; 4]) -> Option<String> {
    item(data, key).map(|(t, b)| {
        assert_eq!(t, 1, "文字项要用 UTF-8 类型");
        String::from_utf8(b.to_vec()).unwrap()
    })
}

#[test]
fn writes_all_text_fields() {
    let m = full_meta(JPEG);
    let data = write(&m);
    assert_eq!(text(&data, b"\xA9nam").as_deref(), Some("雪中行"));
    assert_eq!(text(&data, b"\xA9alb").as_deref(), Some("雪中行"));
    assert_eq!(text(&data, b"\xA9ART").as_deref(), Some("作者甲"));
    assert_eq!(text(&data, b"\xA9wrt").as_deref(), Some("朗读者乙"));
    assert_eq!(text(&data, b"\xA9day").as_deref(), Some("2026"));
    assert_eq!(text(&data, b"\xA9gen").as_deref(), Some("武侠"));
    assert_eq!(
        text(&data, b"ldes").as_deref(),
        Some(m.description.as_str())
    );
    let desc = text(&data, b"desc").unwrap();
    assert!(desc.len() <= 255, "desc 不超过 255 字节");
    assert!(m.description.starts_with(&desc));
}

#[test]
fn short_description_is_written_whole_in_desc() {
    let m = M4bMeta {
        description: "短简介".into(),
        ..full_meta(JPEG)
    };
    let data = write(&m);
    assert_eq!(text(&data, b"desc").as_deref(), Some("短简介"));
    assert_eq!(text(&data, b"ldes").as_deref(), Some("短简介"));
}

#[test]
fn jpeg_and_png_covers_use_their_data_types() {
    let data = write(&full_meta(JPEG));
    assert_eq!(item(&data, b"covr"), Some((13, JPEG)));
    let data = write(&full_meta(PNG));
    assert_eq!(item(&data, b"covr"), Some((14, PNG)));
}

#[test]
fn unknown_cover_format_is_not_written() {
    let data = write(&full_meta(b"GIF89a....."));
    assert!(item(&data, b"covr").is_none());
}

#[test]
fn empty_fields_are_omitted() {
    let m = M4bMeta {
        title: "书".into(),
        ..M4bMeta::default()
    };
    let data = write(&m);
    for key in [
        b"\xA9wrt", b"\xA9day", b"\xA9gen", b"desc", b"ldes", b"covr",
    ] {
        assert!(
            item(&data, key).is_none(),
            "{:?}",
            String::from_utf8_lossy(key)
        );
    }
    // 作者为空时 ©ART 仍写（与 M1 一致）
    assert_eq!(text(&data, b"\xA9ART").as_deref(), Some(""));
}

#[test]
fn detects_cover_format() {
    assert_eq!(cover_format(JPEG), Some(CoverFormat::Jpeg));
    assert_eq!(cover_format(PNG), Some(CoverFormat::Png));
    assert_eq!(cover_format(b"GIF89a"), None);
    assert_eq!(cover_format(&[]), None);
}

#[test]
fn cue_lines_match_chapter_starts() {
    let chapters = [
        Chapter {
            title: "序章".into(),
            start_ms: 0,
        },
        Chapter {
            title: "第一章\t风起\n".into(),
            start_ms: 61_999,
        },
        Chapter {
            title: "第二章".into(),
            start_ms: 3_600_000 + 2 * 60_000 + 3_500,
        },
        Chapter {
            title: "终章".into(),
            start_ms: 101 * 3_600_000,
        },
    ];
    assert_eq!(
        format_cue(&chapters),
        "00:00:00\t序章\n00:01:01\t第一章 风起\n01:02:03\t第二章\n101:00:00\t终章\n"
    );
    assert_eq!(format_cue(&[]), "");
}

/// 审查 M7：完整元数据 + 1 MB 封面 + gapless + 多章同时出现时，moov 变大后 elst、iTunSMPB、
/// 音频与章节文本的 stco 偏移都仍然正确。
#[test]
fn big_cover_with_gapless_and_many_chapters_keeps_offsets_right() {
    const PRIMING: u32 = 2112;
    let mut cover = JPEG[..4].to_vec();
    cover.extend((0..1_048_576u32).map(|i| (i % 253) as u8));
    // 每帧开头是帧号，便于从任意 chunk 偏移认出是第几帧
    let frames: Vec<Vec<u8>> = (0..1200u32)
        .map(|i| {
            let mut f = i.to_be_bytes().to_vec();
            f.extend(std::iter::repeat_n(0xAB, 3 + (i % 7) as usize));
            f
        })
        .collect();
    let valid = frames.len() as u64 * 1024 - u64::from(PRIMING) - 500;
    let chapters: Vec<Chapter> = (0..12)
        .map(|i| Chapter {
            title: format!("第{}章", i + 1),
            start_ms: i * 4_000,
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.m4b");
    let mut w = M4bWriter::create(&path, SAMPLE_RATE, ASC).unwrap();
    w.set_gapless(Gapless {
        priming_samples: PRIMING,
        valid_samples: valid,
    });
    w.push_frames(&frames).unwrap();
    w.finish(&chapters, &full_meta(&cover)).unwrap();
    let data = std::fs::read(&path).unwrap();
    assert!(find(&data, &["moov"]).unwrap().body.len() > 1_048_576);

    let traks = find_all(&data, &["moov", "trak"]);
    let audio = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"soun")
        .unwrap();
    let elst = find_in(&data, audio, &["edts", "elst"]).expect("elst");
    assert_eq!(be_u32(elst.body, 12), PRIMING);
    assert_eq!(
        u64::from(be_u32(elst.body, 8)),
        valid * 1000 / u64::from(SAMPLE_RATE)
    );
    let smpb = format!(" 00000000 {PRIMING:08X} {:08X} {valid:016X}", 500);
    assert!(
        data.windows(smpb.len()).any(|w| w == smpb.as_bytes()),
        "iTunSMPB 不对"
    );

    // 音频：每个 chunk 偏移处都正好是某一帧的完整内容，且第一个 chunk 是第 0 帧
    let stco = find_in(&data, audio, &["mdia", "minf", "stbl", "stco"]).unwrap();
    let chunks = be_u32(stco.body, 4) as usize;
    for c in 0..chunks {
        let off = be_u32(stco.body, 8 + c * 4) as usize;
        let idx = be_u32(&data, off) as usize;
        assert!(c > 0 || idx == 0);
        assert_eq!(&data[off..off + frames[idx].len()], frames[idx].as_slice());
    }
    let last = be_u32(stco.body, 8 + (chunks - 1) * 4) as usize;
    assert!(
        last > data.len() - 50_000,
        "最后一个 chunk 应在文件末尾附近"
    );

    // 章节文本轨：第一个样本是第 1 章标题；chpl 有 12 章
    let text = traks
        .iter()
        .find(|t| &handler_of(&data, t) == b"text")
        .unwrap();
    let tstco = find_in(&data, text, &["mdia", "minf", "stbl", "stco"]).unwrap();
    let off = be_u32(tstco.body, 8) as usize;
    let len = u16::from_be_bytes([data[off], data[off + 1]]) as usize;
    assert_eq!(&data[off + 2..off + 2 + len], "第1章".as_bytes());
    let chpl = parse_chpl(find(&data, &["moov", "udta", "chpl"]).unwrap().body);
    assert_eq!(chpl.len(), 12);
    assert!(data.windows(cover.len()).any(|w| w == cover.as_slice()));
}
