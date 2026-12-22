// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! export_book：用 Rust 写的假编码器跑完整流程（真 AAC 编码在 Swift 端测）。
//! 并发、取消、体积预检、快照和清理见 export_lifecycle.rs。

mod common;
mod export_common;

use std::sync::Arc;

use aw_ffi::{
    BlockState, CancelToken, ChapterStream, ExportError, ExportFileKind, ExportPhase, ExportSplit,
};
use aw_project::Structure;
use common::{SR, create, create_with, f32le, narrated, ready_chapter, segment_ids};
use export_common::*;

#[tokio::test]
async fn playback_equals_export_pcm() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::PerChapter, false)).await;
    let files = r.expect("导出");
    assert_eq!(files.len(), 3);
    let exported = enc.files.lock().unwrap();
    for (i, c) in narrated(&f).iter().enumerate() {
        let s = ChapterStream::open(f.project.clone(), c.id, 0).unwrap();
        let mut played = Vec::new();
        loop {
            let b = s.next_block(20_000).unwrap();
            if b.state != BlockState::Audio {
                assert_eq!(b.state, BlockState::End);
                break;
            }
            played.extend(f32le(&b.pcm_f32le));
        }
        assert_eq!(played.len(), exported[i].len(), "第 {i} 章长度");
        assert!(
            played
                .iter()
                .zip(&exported[i])
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "第 {i} 章样本不同"
        );
    }
}

/// seg4b I4：全部就绪且没有失败句时，跳过失败句的播放流与导出前的 PCM 逐位相同。
#[tokio::test]
async fn skipping_playback_equals_export_pcm_when_all_ready() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::PerChapter, false)).await;
    r.expect("导出");
    let exported = enc.files.lock().unwrap();
    for (i, c) in narrated(&f).iter().enumerate() {
        let opts = aw_ffi::StreamOptions { skip_failed: true };
        let s = ChapterStream::open_with(f.project.clone(), c.id, 0, opts).unwrap();
        let mut played = Vec::new();
        loop {
            let b = s.next_block(20_000).unwrap();
            if b.state != BlockState::Audio {
                assert_eq!(b.state, BlockState::End);
                break;
            }
            played.extend(f32le(&b.pcm_f32le));
        }
        assert_eq!(played.len(), exported[i].len(), "第 {i} 章长度");
        assert!(
            played
                .iter()
                .zip(&exported[i])
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "第 {i} 章样本不同"
        );
    }
}

#[tokio::test]
async fn whole_book_m4b_chapters() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let files = r.expect("导出");
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.kind, ExportFileKind::M4b);
    assert!(
        file.path.ends_with(&format!("{}.m4b", title(&f))),
        "{}",
        file.path
    );
    assert_eq!(file.chapters.len(), 3);
    assert_eq!(file.chapters[0].title, "第一卷 少年 · 第一章 开始");
    let total = enc.files.lock().unwrap()[0].len() as u64;
    assert_eq!(
        file.duration_ms,
        (total * 1000 + u64::from(SR) / 2) / u64::from(SR)
    );
    let mut acc = 0u64;
    for (i, c) in narrated(&f).iter().enumerate() {
        let t = f.project.chapter_timeline(c.id).unwrap();
        assert!(
            file.chapters[i].start_ms.abs_diff(acc) <= i as u64,
            "第 {i} 章起点"
        );
        acc += t.duration_ms;
    }
    let bytes = std::fs::read(&file.path).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    // M2 §11-4：M4B 旁边另出同名 cue 表
    let t = title(&f);
    assert_eq!(
        names(out.path()),
        [format!("{t}.cue.txt"), format!("{t}.m4b")]
    );
}

#[tokio::test]
async fn per_chapter_files_and_srt() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::PerChapter, true)).await;
    let files = r.expect("导出");
    let t = title(&f);
    assert_eq!(
        names(out.path()),
        [
            format!("{t} - 001 第一章 开始.m4a"),
            format!("{t} - 001 第一章 开始.srt"),
            format!("{t} - 002 第二章 继续.m4a"),
            format!("{t} - 002 第二章 继续.srt"),
            format!("{t} - 003 第三章 结束.m4a"),
            format!("{t} - 003 第三章 结束.srt"),
        ]
    );
    for (file, c) in files.iter().zip(narrated(&f)) {
        assert_eq!(file.kind, ExportFileKind::M4a);
        let srt = std::fs::read_to_string(file.srt_path.as_ref().unwrap()).unwrap();
        let segs = f.project.segments(c.id, 0, 1000).unwrap();
        let spoken = segs
            .iter()
            .filter(|s| s.kind != aw_ffi::SegmentKind::Pause)
            .count();
        assert_eq!(srt.matches(" --> ").count(), spoken);
        assert!(srt.starts_with("1\n00:00:01,500 --> "), "{srt}");
        assert!(srt.contains(&segs[0].text_raw));
        let last_end = srt.lines().rfind(|l| l.contains(" --> ")).unwrap();
        let end = &last_end[17..];
        let ms: u64 = end[9..12].parse::<u64>().unwrap()
            + 1000 * end[6..8].parse::<u64>().unwrap()
            + 60_000 * end[3..5].parse::<u64>().unwrap();
        assert!(ms <= file.duration_ms, "字幕超出时长");
    }
}

#[tokio::test]
async fn existing_file_gets_suffix() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let old = out.path().join(format!("{}.m4b", title(&f)));
    std::fs::write(&old, b"old").unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, true)).await;
    let files = r.expect("导出");
    assert!(files[0].path.ends_with(&format!("{} (2).m4b", title(&f))));
    assert!(files[0].srt_path.as_ref().unwrap().ends_with(" (2).srt"));
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
}

#[tokio::test]
async fn not_ready_lists_first_ten() {
    let body: String = (0..12).map(|i| format!("第{i}句。")).collect();
    let text =
        format!("书名\n第一章 长章\n\u{3000}\u{3000}{body}\n第二章 短\n\u{3000}\u{3000}一句。\n");
    let f = create_with(&text, Structure::Volumes);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let Err(ExportError::NotReady {
        message,
        segments,
        total,
    }) = r
    else {
        panic!("应报未就绪：{r:?}");
    };
    assert_eq!(total, 15, "两个标题 + 12 + 1");
    assert_eq!(segments.len(), 10);
    assert_eq!(segments[0].chapter_title, "第一章 长章");
    assert_eq!(segments[0].segment_index, 1);
    assert_eq!(segments[9].segment_index, 10);
    assert!(
        message.contains("15") && message.contains("第一章 长章"),
        "{message}"
    );
    assert!(names(out.path()).is_empty());
}

#[tokio::test]
async fn too_many_chapters() {
    let text: String = (1..=256)
        .map(|i| format!("第{i}章 章\n\u{3000}\u{3000}正文。\n"))
        .collect();
    let f = create_with(&format!("书\n{text}"), Structure::Volumes);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let Err(ExportError::TooManyChapters { message }) = r else {
        panic!("应报章节太多：{r:?}");
    };
    assert!(message.contains("每卷一个文件"), "{message}");
}

#[tokio::test]
async fn cancel_removes_unfinished_file() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    let listener = Arc::new(Progress {
        cancel_on_encoding: Some(cancel.clone()),
        ..Default::default()
    });
    let enc = Arc::new(FakeEncoder::default());
    let r = run(
        &f,
        options(out.path(), ExportSplit::WholeBook, true),
        enc,
        listener,
        cancel,
    )
    .await;
    assert!(matches!(r, Err(ExportError::Cancelled { .. })), "{r:?}");
    assert!(names(out.path()).is_empty(), "{:?}", names(out.path()));
    assert_eq!(names(&f.path.join("cache/exports")), ["gc.lock"]);
}

#[tokio::test]
async fn only_narrated_chapters() {
    let f = create();
    let chapters = narrated(&f);
    for c in &chapters[..2] {
        ready_chapter(&f, c.id, &[]);
    }
    f.project
        .set_chapter_narrate(chapters[2].id, false)
        .unwrap();
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    assert_eq!(r.expect("导出")[0].chapters.len(), 2);
}

#[tokio::test]
async fn progress_events_in_order() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let listener = Arc::new(Progress::default());
    let enc = Arc::new(FakeEncoder::default());
    run(
        &f,
        options(out.path(), ExportSplit::PerVolume, false),
        enc,
        listener.clone(),
        CancelToken::new(),
    )
    .await
    .expect("导出");
    let ev = listener.events.lock().unwrap();
    let phases: Vec<(u32, u32, ExportPhase)> = ev
        .iter()
        .map(|e| (e.file_index, e.chapter_done, e.phase))
        .collect();
    use ExportPhase::*;
    assert_eq!(
        phases,
        [
            (0, 0, Measuring),
            (0, 0, Encoding),
            (0, 1, Measuring),
            (0, 1, Encoding),
            (0, 2, Writing),
            (1, 2, Measuring),
            (1, 2, Encoding),
            (1, 3, Writing),
        ]
    );
    assert!(ev.iter().all(|e| e.file_count == 2 && e.chapter_total == 3));
}

#[tokio::test]
async fn encoder_error_cleans_up() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder {
        fail_encode: true,
        ..Default::default()
    });
    let r = run(
        &f,
        options(out.path(), ExportSplit::WholeBook, true),
        enc,
        Arc::new(Progress::default()),
        CancelToken::new(),
    )
    .await;
    assert!(matches!(r, Err(ExportError::Encoder { .. })), "{r:?}");
    assert!(names(out.path()).is_empty());
    assert_eq!(names(&f.path.join("cache/exports")), ["gc.lock"]);
}

#[tokio::test]
async fn missing_out_dir_is_invalid() {
    let f = create();
    let (r, _) = simple(
        &f,
        options(
            std::path::Path::new("/nonexistent/aw-out"),
            ExportSplit::WholeBook,
            false,
        ),
    )
    .await;
    assert!(matches!(r, Err(ExportError::Invalid { .. })), "{r:?}");
    let _ = segment_ids(&f, narrated(&f)[0].id);
}
