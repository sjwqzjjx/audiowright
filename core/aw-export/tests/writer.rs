// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use std::path::{Path, PathBuf};

use aw_export::{Chapter, ExportError, FileKind, M4bMeta, M4bWriter, write_m4b};
use common::*;

const SAMPLE_RATE: u32 = 24_000;
const ASC: [u8; 2] = [0x13, 0x08];

/// 假 AAC 帧，和 tests/m4b.rs 一样：内容是帧序号，长度 6–13 字节。
fn frames_for_seconds(seconds: u64) -> Vec<Vec<u8>> {
    let n = (seconds * u64::from(SAMPLE_RATE)).div_ceil(1024) as usize;
    (0..n)
        .map(|i| {
            let mut f = (i as u32).to_be_bytes().to_vec();
            f.extend(std::iter::repeat_n(0xAB, 2 + i % 8));
            f
        })
        .collect()
}

fn chapters() -> Vec<Chapter> {
    [(0, "序章"), (10_000, "第一章 风起"), (21_500, "第二章")]
        .iter()
        .map(|&(start_ms, t)| Chapter {
            title: t.into(),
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

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// 用旧的一次性 `write_m4b` 生成金样本。只在改动前跑一次：
/// `cargo test -p aw-export --test writer -- --ignored regenerate_legacy_fixtures`
#[test]
#[ignore = "只用来重新生成金样本"]
fn regenerate_legacy_fixtures() {
    let frames = frames_for_seconds(30);
    write_m4b(
        &fixture("legacy_chapters.m4b"),
        &frames,
        ASC,
        SAMPLE_RATE,
        &chapters(),
        &meta(),
    )
    .unwrap();
    let plain = M4bMeta {
        cover: None,
        ..meta()
    };
    write_m4b(
        &fixture("legacy_plain.m4b"),
        &frames,
        ASC,
        SAMPLE_RATE,
        &[],
        &plain,
    )
    .unwrap();
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// 分几批 push，模拟边编码边写。
fn stream_write(
    out: &Path,
    kind: FileKind,
    frames: &[Vec<u8>],
    chapters: &[Chapter],
    meta: &M4bMeta,
) -> Result<(), ExportError> {
    let mut w = M4bWriter::create_with_kind(out, SAMPLE_RATE, ASC, kind)?;
    for batch in frames.chunks(101) {
        w.push_frames(batch)?;
    }
    w.finish(chapters, meta)
}

#[test]
fn writer_matches_legacy_bytes_with_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    stream_write(
        &out,
        FileKind::M4b,
        &frames_for_seconds(30),
        &chapters(),
        &meta(),
    )
    .unwrap();
    assert!(std::fs::read(&out).unwrap() == std::fs::read(fixture("legacy_chapters.m4b")).unwrap());
    assert_eq!(files_in(dir.path()), vec!["book.m4b"]);
}

#[test]
fn writer_matches_legacy_bytes_without_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    let plain = M4bMeta {
        cover: None,
        ..meta()
    };
    stream_write(&out, FileKind::M4b, &frames_for_seconds(30), &[], &plain).unwrap();
    assert!(std::fs::read(&out).unwrap() == std::fs::read(fixture("legacy_plain.m4b")).unwrap());
}

#[test]
fn write_m4b_matches_legacy_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    write_m4b(
        &out,
        &frames_for_seconds(30),
        ASC,
        SAMPLE_RATE,
        &chapters(),
        &meta(),
    )
    .unwrap();
    assert!(std::fs::read(&out).unwrap() == std::fs::read(fixture("legacy_chapters.m4b")).unwrap());
}

#[test]
fn failure_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    let bad = vec![
        Chapter {
            title: "x".into(),
            start_ms: 0,
        },
        Chapter {
            title: "y".into(),
            start_ms: 999_999,
        },
    ];
    let err = stream_write(&out, FileKind::M4b, &frames_for_seconds(5), &bad, &meta()).unwrap_err();
    assert!(
        matches!(err, ExportError::ChapterOutOfRange { index: 1 }),
        "{err:?}"
    );
    assert!(
        files_in(dir.path()).is_empty(),
        "{:?}",
        files_in(dir.path())
    );
}

#[test]
fn empty_audio_fails_without_files() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    let err = stream_write(&out, FileKind::M4b, &[], &[], &meta()).unwrap_err();
    assert!(matches!(err, ExportError::EmptyAudio), "{err:?}");
    assert!(files_in(dir.path()).is_empty());
}

#[test]
fn drop_without_finish_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("book.m4b");
    {
        let mut w = M4bWriter::create(&out, SAMPLE_RATE, ASC).unwrap();
        w.push_frames(&frames_for_seconds(2)).unwrap();
        assert!(
            !files_in(dir.path()).is_empty(),
            "push 时应该已经写临时文件"
        );
    }
    assert!(files_in(dir.path()).is_empty());
    let w = M4bWriter::create(&out, SAMPLE_RATE, ASC).unwrap();
    w.abort();
    assert!(files_in(dir.path()).is_empty());
}

#[test]
fn m4a_has_no_chapter_track_and_m4a_brand() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("001.m4a");
    stream_write(&out, FileKind::M4a, &frames_for_seconds(5), &[], &meta()).unwrap();
    let data = std::fs::read(&out).unwrap();
    let ftyp = find(&data, &["ftyp"]).unwrap();
    assert_eq!(&ftyp.body[0..4], b"M4A ");
    assert_eq!(find_all(&data, &["moov", "trak"]).len(), 1);
    assert!(find(&data, &["moov", "udta", "chpl"]).is_none());
    assert!(find(&data, &["moov", "udta", "meta", "ilst"]).is_some());
}

#[test]
fn m4a_rejects_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("001.m4a");
    let err = stream_write(
        &out,
        FileKind::M4a,
        &frames_for_seconds(5),
        &chapters()[..1],
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, ExportError::ChaptersInM4a), "{err:?}");
    assert!(files_in(dir.path()).is_empty());
}

#[test]
fn duration_ms_tracks_frames() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = M4bWriter::create(&dir.path().join("a.m4b"), SAMPLE_RATE, ASC).unwrap();
    assert_eq!((w.frame_count(), w.duration_ms()), (0, 0));
    w.push_frames(&frames_for_seconds(3)).unwrap();
    // 3 s → 71 帧 × 1024 / 24000 = 3029 ms
    assert_eq!((w.frame_count(), w.duration_ms()), (71, 3029));
    w.abort();
}

#[test]
fn too_many_chapters_message_suggests_per_volume() {
    let err = ExportError::TooManyChapters { count: 300 };
    assert!(err.to_string().contains("每卷一个文件"), "{err}");
}

#[test]
fn refuses_mismatched_aac_rate_before_creating_temporary_data() {
    let dir = tempfile::tempdir().unwrap();
    let asc = aw_export::aac_lc_config(44100, 2).unwrap();
    assert!(M4bWriter::create(&dir.path().join("音乐.m4b"), 48000, asc).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
