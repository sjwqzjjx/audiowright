// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! M1 验收样本：`core/testdata/xiyouji-100k.txt`（《西游记》前十四回，约 10 万字）。
//! 同一份文本再由测试现场拼成 EPUB 导入一次，两条路径的章数、字数要一致。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use aw_import::{ImportedBook, open_source};
use aw_project::{CreateOptions, Project, SegmentKind, Structure, create_project};
use zip::write::SimpleFileOptions;

/// 设计 §3：10 万字 TXT 预览 < 1 s，建项目 < 3 s（release）。
const PREVIEW_LIMIT: Duration = Duration::from_secs(1);
const CREATE_LIMIT: Duration = Duration::from_secs(3);
const CHAPTERS: usize = 14;

fn sample_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/xiyouji-100k.txt")
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let out = f();
    (out, start.elapsed())
}

fn create(book: &ImportedBook, dir: &Path) -> (PathBuf, Duration) {
    let dest = dir.join("西游记.awproj");
    let opts = CreateOptions {
        structure: Structure::Volumes,
        language: None,
    };
    let (result, elapsed) =
        timed(|| create_project(book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)));
    result.expect("建项目");
    (dest, elapsed)
}

#[test]
fn sample_txt_100k() {
    let (book, preview) = timed(|| open_source(&sample_path()).expect("导入样本"));
    let chapters: Vec<_> = book.preview.chapters().collect();
    assert_eq!(chapters.len(), CHAPTERS);
    assert!(
        chapters
            .iter()
            .all(|c| c.title.starts_with('第') && c.title.contains('回'))
    );
    let chars: u32 = chapters.iter().map(|c| c.char_count).sum();
    assert!((90_000..=110_000).contains(&chars), "字数 {chars}");
    assert!(
        book.preview.warnings.is_empty(),
        "{:?}",
        book.preview.warnings
    );

    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, create_time) = create(&book, dir.path());
    eprintln!("10 万字 TXT：预览 {preview:?}，建项目 {create_time:?}");
    let project = Project::open(&dest).expect("打开");
    let first = project.chapters().expect("章")[0].id;
    let segs = project.segments(first, 0, 10_000).expect("句子");
    assert!(segs.iter().any(|s| s.kind == SegmentKind::Dialogue));
    assert!(
        segs.iter()
            .all(|s| s.text_raw.chars().count() <= aw_text::MAX_ZH_CHARS + 20)
    );
    if !cfg!(debug_assertions) {
        assert!(preview < PREVIEW_LIMIT, "预览用时 {preview:?}");
        assert!(create_time < CREATE_LIMIT, "建项目用时 {create_time:?}");
    }
}

#[test]
fn sample_txt_as_epub() {
    let txt = open_source(&sample_path()).expect("导入样本");
    let dir = tempfile::tempdir().expect("临时目录");
    let epub_path = dir.path().join("西游记.epub");
    write_epub(&txt, &epub_path);
    let epub = open_source(&epub_path).expect("导入 EPUB");
    let titles = |b: &ImportedBook| {
        b.preview
            .chapters()
            .map(|c| c.title.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&epub), titles(&txt));
    let chars = |b: &ImportedBook| b.preview.chapters().map(|c| c.char_count).sum::<u32>();
    assert_eq!(chars(&epub), chars(&txt));
    let (dest, _) = create(&epub, dir.path());
    assert_eq!(
        Project::open(&dest)
            .expect("打开")
            .chapters()
            .expect("章")
            .len(),
        CHAPTERS
    );
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 每回一个 XHTML，加 nav 目录。
fn write_epub(book: &ImportedBook, path: &Path) {
    let file = std::fs::File::create(path).expect("建文件");
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    let mut put = |name: &str, data: &str| {
        zip.start_file(name, opts).expect("zip");
        zip.write_all(data.as_bytes()).expect("zip");
    };
    put("mimetype", "application/epub+zip");
    put(
        "META-INF/container.xml",
        r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    );
    let (mut manifest, mut spine, mut nav) = (String::new(), String::new(), String::new());
    for (i, ch) in book.preview.chapters().enumerate() {
        let body: String = book
            .chapter_paragraphs(ch)
            .iter()
            .map(|p| format!("<p>{}</p>", escape(p)))
            .collect();
        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>c</title></head><body><h1>{}</h1>{body}</body></html>"#,
            escape(&ch.title)
        );
        put(&format!("c{i}.xhtml"), &doc);
        manifest.push_str(&format!(
            r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
        nav.push_str(&format!(
            r#"<li><a href="c{i}.xhtml">{}</a></li>"#,
            escape(&ch.title)
        ));
    }
    put(
        "nav.xhtml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{nav}</ol></nav></body></html>"#
        ),
    );
    put(
        "content.opf",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>西遊記</dc:title><dc:creator>吳承恩</dc:creator><dc:language>zh</dc:language></metadata><manifest>{manifest}<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/></manifest><spine>{spine}</spine></package>"#
        ),
    );
    zip.finish().expect("zip finish");
}
