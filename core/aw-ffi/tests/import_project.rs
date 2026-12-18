// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI 层走完“打开 → 编辑预览 → 建项目 → 打开项目 → 读句子 → 改文字”。

use std::sync::{Arc, Mutex};

use aw_ffi::{
    CancelToken, ImportError, ImportNodeKind, ImportProgressListener, ImportSession, Project,
    ProjectCreateOptions, ProjectError, ProjectStructure, SegmentKind,
};

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<(u32, u32, u64)>>,
}

impl ImportProgressListener for Recorder {
    fn on_progress(&self, done_chapters: u32, total_chapters: u32, chars: u64) {
        self.calls
            .lock()
            .expect("锁")
            .push((done_chapters, total_chapters, chars));
    }
}

const TEXT: &str =
    "第一卷\n第一章 开始\n甲说：“你好。”\n乙。\n第二章 继续\n丙。\n第二卷\n第三章 结束\n丁。\n";

fn write_txt(dir: &std::path::Path) -> String {
    let path = dir.join("书.txt");
    std::fs::write(&path, TEXT).expect("写 TXT");
    path.to_string_lossy().into_owned()
}

fn options() -> ProjectCreateOptions {
    ProjectCreateOptions {
        structure: ProjectStructure::Volumes,
        language: None,
    }
}

#[tokio::test]
async fn ffi_flow() {
    let dir = tempfile::tempdir().expect("临时目录");
    let session = ImportSession::open(write_txt(dir.path())).expect("打开");
    let preview = session.preview();
    assert!(preview.has_volumes);
    assert_eq!((preview.volume_count, preview.chapter_count), (2, 3));
    let second = preview
        .nodes
        .iter()
        .find(|n| n.title == "第二章 继续")
        .expect("第二章")
        .id;
    assert_eq!(session.chapter_excerpt(second, 1).expect("摘录"), "丙");
    let merged = session.merge_into_previous(second).expect("合并");
    assert_eq!(merged.chapter_count, 2);
    assert_eq!(session.preview().chapter_count, 2, "会话保存编辑后的预览");
    let renamed = session
        .rename(merged.nodes[1].id, "开篇".into())
        .expect("改名");
    assert_eq!(renamed.nodes[1].title, "开篇");
    assert!(matches!(
        session.split_at(999, 1, "x".into()),
        Err(ImportError::InvalidEdit { .. })
    ));
    assert_eq!(
        session
            .set_kind(merged.nodes[0].id, ImportNodeKind::Volume)
            .expect("不变")
            .chapter_count,
        2
    );

    let dest = dir.path().join("书.awproj").to_string_lossy().into_owned();
    let recorder = Arc::new(Recorder::default());
    let summary = session
        .create_project(
            dest.clone(),
            options(),
            recorder.clone(),
            CancelToken::new(),
        )
        .await
        .expect("建项目");
    assert_eq!(summary.chapter_count, 2);
    let calls = recorder.calls.lock().expect("锁").clone();
    assert_eq!(calls.last().map(|c| (c.0, c.1)), Some((2, 2)));

    let project = Project::open(dest.clone()).expect("打开项目");
    assert_eq!(project.summary().expect("摘要"), summary);
    let chapters = project.chapters().expect("章");
    assert_eq!(chapters[0].title, "开篇");
    let segs = project.segments(chapters[0].id, 0, 100).expect("句子");
    assert_eq!(segs[0].kind, SegmentKind::Heading);
    assert_eq!(segs[0].para_idx, 0);
    assert!(segs.iter().any(|s| s.kind == SegmentKind::Dialogue));
    let new = project
        .update_segment_text(segs[1].id, "一。二。".into())
        .expect("改文字");
    assert_eq!(new.len(), 2);
    assert!(new.iter().all(|s| s.para_idx == segs[1].para_idx));
    assert_eq!(
        project
            .lexicon_add("丙".into(), "bǐng".into())
            .expect("词典"),
        1
    );
    project.set_structure(ProjectStructure::Flat).expect("结构");
    assert_eq!(
        project.chapters().expect("章")[0].display_title,
        "第一卷 · 开篇"
    );

    let again = session
        .create_project(dest, options(), recorder, CancelToken::new())
        .await;
    assert!(matches!(again, Err(ProjectError::AlreadyExists { .. })));
}

#[tokio::test]
async fn cancelled_create_leaves_nothing() {
    let dir = tempfile::tempdir().expect("临时目录");
    let session = ImportSession::open(write_txt(dir.path())).expect("打开");
    let dest = dir.path().join("x.awproj");
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = session
        .create_project(
            dest.to_string_lossy().into_owned(),
            options(),
            Arc::new(Recorder::default()),
            cancel,
        )
        .await;
    assert!(matches!(result, Err(ProjectError::Cancelled { .. })));
    assert!(!dest.exists());
}

#[test]
fn errors_carry_chinese_messages() {
    let err = ImportSession::open("/no/such/file.pdf".into())
        .err()
        .expect("应失败");
    assert!(
        matches!(err, ImportError::UnsupportedFormat { ref message } if message.contains("不支持"))
    );
    let err = Project::open("/no/such/书.awproj".into())
        .err()
        .expect("应失败");
    assert!(matches!(err, ProjectError::NotFound { ref message } if message.contains("找不到")));
    assert!(err.to_string().contains("找不到"));
}
