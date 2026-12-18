// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 本机可选的压力测试：`AW_SAMPLE_EPUB` 指向《剑来（1-54 册）》EPUB 时运行（`--ignored`）。

use std::time::{Duration, Instant};

use aw_import::{NodeKind, open_source};

/// 设计 §3：《剑来》预览 < 15 s（release）。
const PREVIEW_LIMIT: Duration = Duration::from_secs(15);

#[test]
#[ignore = "需要设置 AW_SAMPLE_EPUB，手动运行"]
fn jianlai_preview() {
    let Ok(path) = std::env::var("AW_SAMPLE_EPUB") else {
        eprintln!("没有设置 AW_SAMPLE_EPUB，跳过");
        return;
    };
    let start = Instant::now();
    let book = open_source(std::path::Path::new(&path)).expect("导入《剑来》");
    let elapsed = start.elapsed();
    let p = &book.preview;
    let volumes = p
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .count();
    let chapters: Vec<_> = p.chapters().collect();
    let body = chapters.iter().filter(|c| c.narrate).count();
    let chars: u64 = chapters.iter().map(|c| u64::from(c.char_count)).sum();
    eprintln!(
        "预览用时 {elapsed:?}；卷 {volumes}，章 {}（朗读 {body}），字数 {chars}，警告 {}",
        chapters.len(),
        p.warnings.len()
    );
    for w in p.warnings.iter().take(10) {
        eprintln!("  警告：{}", w.message);
    }
    assert_eq!(volumes, 54);
    assert_eq!(body, 533);
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < PREVIEW_LIMIT,
            "预览用时 {elapsed:?} 超过 {PREVIEW_LIMIT:?}"
        );
    }
}
