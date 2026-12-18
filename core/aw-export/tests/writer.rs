// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use std::path::{Path, PathBuf};

use aw_export::{Chapter, M4bMeta, write_m4b};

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
        cover_jpeg: Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9]),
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
        cover_jpeg: None,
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
