// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! M2 §11-4：书名、作者、朗读者、年份、类型、简介、封面写进 iTunes 元数据；cue 表。

mod common;

use aw_export::{Chapter, CoverFormat, M4bMeta, cover_format, format_cue, write_m4b};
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
