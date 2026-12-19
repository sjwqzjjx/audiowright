// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI：PDF 抽取结果入口、新格式、“可能是前置页”提示。

use std::sync::Arc;

use aw_ffi::{
    CancelToken, ChapterKind, ImportError, ImportProgressListener, ImportSession, PdfMeta,
    PdfOutlineEntry, Project, ProjectCreateOptions, ProjectStructure, SourceFormat,
};

struct Silent;

impl ImportProgressListener for Silent {
    fn on_progress(&self, _: u32, _: u32, _: u64) {}
}

fn pages() -> Vec<String> {
    [
        "山海旧事\n林知远 著",
        "ISBN 978-7-0000-0000-0\n版权所有 侵权必究",
        "第一章 风起\n　　风从山那边吹过来。\n1",
        "山海旧事\n　　阿青站在码头上。\n2",
        "第二章 云涌\n　　云压得很低。\n3",
        "山海旧事\n　　雨落下来。\n4",
        "后记\n　　写了三年。\n5",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn outline() -> Vec<PdfOutlineEntry> {
    [
        ("版权信息", 1),
        ("第一章 风起", 2),
        ("第二章 云涌", 4),
        ("后记", 6),
    ]
    .iter()
    .map(|(t, p)| PdfOutlineEntry {
        title: t.to_string(),
        page_index: *p,
        depth: 0,
    })
    .collect()
}

#[tokio::test]
async fn pdf_extracted_preview_and_project() {
    let dir = tempfile::tempdir().expect("临时目录");
    let src = dir.path().join("山海旧事.pdf");
    std::fs::write(&src, b"%PDF-1.4 placeholder").expect("写源文件");
    let session = ImportSession::import_pdf_extracted(
        src.to_string_lossy().into_owned(),
        pages(),
        outline(),
        PdfMeta {
            title: Some("山海旧事".into()),
            author: Some("林知远".into()),
        },
    )
    .expect("组装");
    let p = session.preview();
    assert_eq!(p.format, SourceFormat::Pdf);
    assert_eq!(p.title, "山海旧事");
    let kinds: Vec<(String, ChapterKind, bool)> = p
        .nodes
        .iter()
        .map(|n| (n.title.clone(), n.chapter_kind, n.narrate))
        .collect();
    assert_eq!(
        kinds,
        [
            ("正文前".to_string(), ChapterKind::Front, false),
            ("版权信息".to_string(), ChapterKind::Front, false),
            ("第一章 风起".to_string(), ChapterKind::Body, true),
            ("第二章 云涌".to_string(), ChapterKind::Body, true),
            ("后记".to_string(), ChapterKind::Back, false),
        ]
    );
    assert!(p.nodes.iter().all(|n| !n.maybe_front));
    let dest = dir.path().join("out.awproj");
    let summary = session
        .create_project(
            dest.to_string_lossy().into_owned(),
            ProjectCreateOptions {
                structure: ProjectStructure::Flat,
                language: None,
            },
            Arc::new(Silent),
            CancelToken::new(),
        )
        .await
        .expect("建项目");
    let project = Project::open(summary.path).expect("打开项目");
    assert_eq!(project.chapters().expect("章").len(), 5);
}

#[test]
fn scanned_pdf_message() {
    let err = ImportSession::import_pdf_extracted(
        "/books/扫描.pdf".into(),
        vec![String::new(); 3],
        Vec::new(),
        PdfMeta {
            title: None,
            author: None,
        },
    )
    .err()
    .expect("应失败");
    assert!(
        matches!(&err, ImportError::UnsupportedFormat { message } if message.contains("没有文字层")),
        "{err:?}"
    );
}

#[test]
fn markdown_maybe_front_hint() {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("书.md");
    let body = "风来了。".repeat(600);
    std::fs::write(
        &path,
        format!("# 说明\n\n本书由某某出版社出版。\n\n# 风起\n\n{body}\n\n# 云涌\n\n{body}\n"),
    )
    .expect("写文件");
    let p = ImportSession::open(path.to_string_lossy().into_owned())
        .expect("打开")
        .preview();
    assert_eq!(p.format, SourceFormat::Markdown);
    let hint: Vec<(&str, bool, bool)> = p
        .nodes
        .iter()
        .map(|n| (n.title.as_str(), n.narrate, n.maybe_front))
        .collect();
    assert_eq!(
        hint,
        [
            ("说明", true, true),
            ("风起", true, false),
            ("云涌", true, false)
        ]
    );
}
