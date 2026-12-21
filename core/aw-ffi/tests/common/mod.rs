// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 拼接 / 导出测试辅助：建小项目，给句子写假的缓存 WAV 并标为就绪。

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use aw_project::{CreateOptions, ReadyInfo, SegmentKind, Structure, cache_file, create_project};

pub const SR: u32 = 24_000;

/// 两卷三章；第一卷前有“内容简介”（不朗读）。第一章含对话和停顿标记。
pub const SAMPLE: &str = "测试书\n内容简介\n这是一本测试书。\n\
第一卷 少年\n\
第一章 开始\n\
\u{3000}\u{3000}天气很好。他说：“走吧。”\n\
\u{3000}\u{3000}甲。[pause 400ms]乙。\n\
第二章 继续\n\
\u{3000}\u{3000}第二章正文。又一句。\n\
第二卷 青年\n\
第三章 结束\n\
\u{3000}\u{3000}第三章正文。\n";

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub path: PathBuf,
    pub project: Arc<aw_ffi::Project>,
}

pub fn create_with(text: &str, structure: Structure) -> Fixture {
    let dir = tempfile::tempdir().expect("临时目录");
    let src = dir.path().join("书.txt");
    std::fs::write(&src, text).expect("写 TXT");
    let book = aw_import::open_source(&src).expect("导入");
    let path = dir.path().join("书.awproj");
    let opts = CreateOptions {
        structure,
        language: None,
    };
    create_project(&book, &path, &opts, &mut |_| {}, &AtomicBool::new(false)).expect("建项目");
    let project = aw_ffi::Project::open(path.to_string_lossy().into_owned()).expect("打开");
    Fixture { dir, path, project }
}

pub fn create() -> Fixture {
    create_with(SAMPLE, Structure::Volumes)
}

/// 一句的假音频：频率、长度随 id 变化，幅度 0.3。
pub fn tone_for(id: i64) -> Vec<f32> {
    let secs = 0.6 + (id % 5) as f32 * 0.15;
    let freq = 300.0 + (id % 7) as f32 * 60.0;
    let n = (secs * SR as f32) as usize;
    (0..n)
        .map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * freq / SR as f32).sin())
        .collect()
}

pub fn write_wav(path: &Path, samples: &[f32]) {
    std::fs::create_dir_all(path.parent().expect("父目录")).expect("建目录");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SR,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).expect("建 WAV");
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .expect("写样本");
    }
    w.finalize().expect("写完 WAV");
}

/// 把一句标为就绪：写缓存 WAV（键里带 `salt`，换 salt 就是换了一版）。停顿句直接就绪。
pub fn make_ready(path: &Path, segment_id: i64, salt: u32) {
    make_ready_with(
        path,
        segment_id,
        salt,
        &tone_for(segment_id + i64::from(salt)),
    );
}

/// 同 [`make_ready`]，音频用给定的样本。
pub fn make_ready_with(path: &Path, segment_id: i64, salt: u32, samples: &[f32]) {
    let p = aw_project::Project::open(path).expect("打开");
    let c = p.candidate(segment_id).expect("句子");
    let key = if c.kind == SegmentKind::Pause {
        None
    } else {
        let key = format!("{:032x}{:032x}", segment_id, salt);
        write_wav(&cache_file(path, &key), samples);
        Some(key)
    };
    let info = ReadyInfo {
        render_key: key,
        model_id: Some("m".into()),
        model_profile: Some("p".into()),
        duration_ms: 1000,
    };
    assert!(p.mark_ready(segment_id, c.rev, &info).expect("标就绪"));
}

pub fn segment_ids(f: &Fixture, chapter_id: i64) -> Vec<i64> {
    f.project
        .segments(chapter_id, 0, 10_000)
        .expect("句子")
        .iter()
        .map(|s| s.id)
        .collect()
}

/// 一章全部就绪，`except` 里的下标除外。
pub fn ready_chapter(f: &Fixture, chapter_id: i64, except: &[usize]) {
    for (i, id) in segment_ids(f, chapter_id).into_iter().enumerate() {
        if !except.contains(&i) {
            make_ready(&f.path, id, 0);
        }
    }
}

/// 朗读的正文章。
pub fn narrated(f: &Fixture) -> Vec<aw_ffi::ChapterInfo> {
    f.project
        .chapters()
        .expect("章")
        .into_iter()
        .filter(|c| c.narrate)
        .collect()
}

pub fn f32le(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}
