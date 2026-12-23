// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出途中素材丢失：没同意缺音轨时停下报错，写清已完成的章，不留半成品。

mod common;
mod export_common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aw_ffi::{
    CancelToken, ExportError, ExportListener, ExportPhase, ExportProgress, ExportSplit,
    ExportedFile, MixSettings, export_book,
};
use common::{Fixture, create, narrated, segment_ids};
use export_common::{FakeEncoder, names, options, ready_all};
use ring::digest::{SHA256, digest};

/// 每章铺一条循环音轨，返回素材文件。
fn beds(f: &Fixture) -> PathBuf {
    let bytes: Vec<u8> = (0..48_000)
        .flat_map(|_| [0.05f32.to_le_bytes(), 0.05f32.to_le_bytes()])
        .flatten()
        .collect();
    let hash: String = digest(&SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let dir = f.path.join("sounds");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{hash}.f32"));
    std::fs::write(&path, bytes).unwrap();
    let mut s = MixSettings::new(hash, "雨声".into(), "ambience".into(), 48_000);
    s.range_mode = "chapter".into();
    s.looping = true;
    for c in narrated(f) {
        let first = segment_ids(f, c.id)[0];
        let rev = f.project.edit_status().unwrap().revision;
        f.project
            .save_mix_clip(rev, None, first, first, s.clone())
            .unwrap();
    }
    path
}

/// 编码到第 `at` 章时弄坏素材：`remove` 删掉，否则截短。
struct Breaker {
    path: PathBuf,
    at: u32,
    remove: bool,
    finished: Mutex<Vec<ExportedFile>>,
}

impl ExportListener for Breaker {
    fn on_progress(&self, p: ExportProgress) {
        if p.phase == ExportPhase::Encoding && p.chapter_done == self.at {
            if self.remove {
                let _ = std::fs::remove_file(&self.path);
            } else {
                std::fs::write(&self.path, [0; 8]).unwrap();
            }
        }
    }
    fn on_file_finished(&self, file: ExportedFile) {
        self.finished.lock().unwrap().push(file);
    }
}

async fn run(
    split: ExportSplit,
    at: u32,
    remove: bool,
    accept: bool,
) -> (
    Fixture,
    Result<Vec<ExportedFile>, ExportError>,
    Vec<String>,
    usize,
) {
    let f = create();
    ready_all(&f);
    let breaker = Arc::new(Breaker {
        path: beds(&f),
        at,
        remove,
        finished: Mutex::default(),
    });
    let dir = tempfile::tempdir().unwrap();
    let mut opts = options(dir.path(), split, true);
    opts.accept_mix_issues = accept;
    let result = export_book(
        f.project.clone(),
        opts,
        Arc::new(FakeEncoder::default()),
        breaker.clone(),
        CancelToken::new(),
    )
    .await;
    let done = breaker.finished.lock().unwrap().len();
    (f, result, names(dir.path()), done)
}

#[tokio::test]
async fn sound_lost_between_chapters_stops_and_names_finished_chapters() {
    let (f, result, files, done) = run(ExportSplit::PerChapter, 0, true, false).await;
    let titles: Vec<_> = narrated(&f).into_iter().map(|c| c.title).collect();
    assert!(titles.len() > 1);
    let Err(ExportError::MixIssues { message, issues }) = result else {
        panic!("途中丢素材应停下：{result:?}")
    };
    assert_eq!(done, 1);
    assert_eq!(files.len(), 2, "只留第一章的音频和字幕：{files:?}");
    assert_eq!(issues.len(), 1);
    assert!(issues[0].message.contains("雨声"));
    assert!(issues[0].message.contains(&titles[1]), "{issues:?}");
    assert!(message.contains("已完成"), "{message}");
    assert!(message.contains(&titles[0]), "{message}");
}

#[tokio::test]
async fn sound_broken_while_encoding_reports_the_track() {
    let (f, result, files, done) = run(ExportSplit::PerChapter, 1, false, false).await;
    let titles: Vec<_> = narrated(&f).into_iter().map(|c| c.title).collect();
    let Err(ExportError::MixIssues { message, issues }) = result else {
        panic!("编码中素材损坏应列出音轨：{result:?}")
    };
    assert_eq!((done, files.len(), issues.len()), (1, 2, 1));
    assert!(message.contains(&titles[0]), "{message}");
}

#[tokio::test]
async fn whole_book_leaves_nothing_behind_when_a_sound_is_lost() {
    let (_, result, files, done) = run(ExportSplit::WholeBook, 0, true, false).await;
    let Err(ExportError::MixIssues { message, .. }) = result else {
        panic!("途中丢素材应停下：{result:?}")
    };
    assert_eq!((files.len(), done), (0, 0), "{files:?}");
    assert!(message.contains("没有写好的文件"), "{message}");
}

#[tokio::test]
async fn accepted_issues_let_export_continue() {
    let (f, result, _, done) = run(ExportSplit::PerChapter, 0, true, true).await;
    let files = result.unwrap();
    assert_eq!(
        (files.len(), done),
        (narrated(&f).len(), narrated(&f).len())
    );
    assert!(files[1].warnings.iter().any(|w| w.contains("雨声")));
}

/// 已同意缺素材后，编码中途素材坏掉：报真正的读取错误，不再让用户确认一遍同样的清单。
#[tokio::test]
async fn accepted_export_reports_the_real_error_when_a_sound_breaks_midway() {
    let (_, result, files, done) = run(ExportSplit::PerChapter, 1, false, true).await;
    assert!(
        matches!(result, Err(ExportError::Audio { .. })),
        "{result:?}"
    );
    assert_eq!((done, files.len()), (1, 2), "{files:?}");
}
