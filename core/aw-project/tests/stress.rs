// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 本机可选的压力测试：`AW_SAMPLE_EPUB` 指向《剑来（1-54 册）》EPUB 时运行（`--ignored`）。
//! 峰值内存用 `/usr/bin/time -l` 在外面量。

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use aw_import::open_source;
use aw_project::{CreateOptions, Structure, create_project};

/// 设计 §3：《剑来》预览 < 15 s、建项目 < 90 s（release）。
const PREVIEW_LIMIT: Duration = Duration::from_secs(15);
const CREATE_LIMIT: Duration = Duration::from_secs(90);

#[test]
#[ignore = "需要设置 AW_SAMPLE_EPUB，手动运行"]
fn jianlai_create_project() {
    let Ok(path) = std::env::var("AW_SAMPLE_EPUB") else {
        eprintln!("没有设置 AW_SAMPLE_EPUB，跳过");
        return;
    };
    let start = Instant::now();
    let book = open_source(std::path::Path::new(&path)).expect("导入《剑来》");
    let preview = start.elapsed();
    let dir = tempfile::tempdir().expect("临时目录");
    let dest = dir.path().join("剑来.awproj");
    let opts = CreateOptions {
        structure: Structure::Volumes,
        language: None,
    };
    let start = Instant::now();
    let summary =
        create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).expect("建项目");
    let create = start.elapsed();
    let db_size = std::fs::metadata(dest.join("project.sqlite"))
        .map(|m| m.len())
        .unwrap_or(0);
    eprintln!(
        "预览 {preview:?}，建项目 {create:?}；卷 {}，章 {}，句 {}，字 {}，数据库 {} MB",
        summary.volume_count,
        summary.chapter_count,
        summary.segment_count,
        summary.char_count,
        db_size / 1_000_000
    );
    assert_eq!(summary.volume_count, 54);
    assert_eq!(book.preview.chapters().filter(|c| c.narrate).count(), 533);
    if !cfg!(debug_assertions) {
        assert!(preview < PREVIEW_LIMIT, "预览用时 {preview:?}");
        assert!(create < CREATE_LIMIT, "建项目用时 {create:?}");
    }
}
