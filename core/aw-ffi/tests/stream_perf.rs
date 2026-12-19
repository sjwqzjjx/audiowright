// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 边渲染边播放的恢复开销：一章几千句、逐句就绪，每就绪一句就把流拉到下一次等待。
//! 总耗时必须随句数线性增长（规模 ×4 用时 < ×8）；release 下另有绝对上限。
//!
//! 基准句数可用环境变量 `AW_STREAM_PERF_BASE` 调（默认 512，大规模是它的 4 倍）。

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use aw_ffi::{BlockState, ChapterStream};
use aw_project::{ReadyInfo, SegmentKind, Structure, cache_file};
use common::{SR, create_with, narrated, segment_ids, write_wav};

const DEFAULT_BASE: usize = 512;
/// 每句 0.45 秒（超过 400 ms，会测句响度）。
const SEGMENT_SECS: f32 = 0.45;
/// release 下大规模（默认 2048 句）的总耗时上限。
const RELEASE_LIMIT: Duration = Duration::from_secs(8);

fn base() -> usize {
    std::env::var("AW_STREAM_PERF_BASE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_BASE)
}

fn book(sentences: usize) -> String {
    let paras: Vec<String> = (0..sentences)
        .collect::<Vec<_>>()
        .chunks(20)
        .map(|c| {
            let body: String = c.iter().map(|i| format!("第{i}句。")).collect();
            format!("\u{3000}\u{3000}{body}\n")
        })
        .collect();
    format!("书\n第一章 长章\n{}", paras.concat())
}

fn short_tone(id: i64) -> Vec<f32> {
    let n = (SEGMENT_SECS * SR as f32) as usize;
    let freq = 300.0 + (id % 7) as f32 * 60.0;
    (0..n)
        .map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * freq / SR as f32).sin())
        .collect()
}

fn mark_ready(p: &aw_project::Project, path: &Path, id: i64) {
    let c = p.candidate(id).expect("句子");
    let key = if c.kind == SegmentKind::Pause {
        None
    } else {
        let key = format!("{id:032x}{:032x}", 0);
        write_wav(&cache_file(path, &key), &short_tone(id));
        Some(key)
    };
    let info = ReadyInfo {
        render_key: key,
        model_id: Some("m".into()),
        model_profile: Some("p".into()),
        duration_ms: 450,
    };
    assert!(p.mark_ready(id, c.rev, &info).expect("标就绪"));
}

/// 逐句就绪、每次拉到等待为止。返回（句数，只算拉流的总耗时，输出样本数）。
fn simulate(sentences: usize) -> (usize, Duration, u64) {
    let f = create_with(&book(sentences), Structure::Volumes);
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    let p = aw_project::Project::open(&f.path).expect("打开");
    let mut spent = Duration::ZERO;
    let started = Instant::now();
    let stream = ChapterStream::open(f.project.clone(), ch, 0).expect("打开流");
    spent += started.elapsed();
    let mut samples = 0u64;
    for (i, &id) in ids.iter().enumerate() {
        mark_ready(&p, &f.path, id);
        let started = Instant::now();
        loop {
            let b = stream.next_block(20_000).expect("拉流");
            match b.state {
                BlockState::Audio => samples += b.pcm_f32le.len() as u64 / 4,
                BlockState::WaitingForRender { segment_id } => {
                    assert_eq!(segment_id, ids[i + 1], "应等下一句");
                    break;
                }
                BlockState::End => {
                    assert_eq!(i, ids.len() - 1, "最后一句就绪后才结束");
                    break;
                }
            }
        }
        spent += started.elapsed();
    }
    (ids.len(), spent, samples)
}

#[test]
fn resume_cost_is_linear_in_segments() {
    let n = base();
    let (small_n, small, small_samples) = simulate(n);
    let (large_n, large, large_samples) = simulate(n * 4);
    eprintln!(
        "M1-BENCH stream_resume small={small_n} 句 {small:?} large={large_n} 句 {large:?} \
         ratio={:.2}",
        large.as_secs_f64() / small.as_secs_f64()
    );
    assert!(large_samples > small_samples * 3, "输出样本数应随句数增长");
    assert!(
        large < small * 8,
        "恢复开销不是线性的：{small_n} 句 {small:?}，{large_n} 句 {large:?}"
    );
    if !cfg!(debug_assertions) && n == DEFAULT_BASE {
        assert!(large < RELEASE_LIMIT, "{large_n} 句用了 {large:?}");
    }
}
