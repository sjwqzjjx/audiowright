// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! PDF 组装：App 用 PDFKit 抽出每页文字、书签和元数据，Rust 去页眉页脚、合段落、切章。
//! 夹具 `tests/fixtures/pdf/*.json` 模拟 PDFKit 的抽取结果（自制文字）。

use std::path::Path;

use aw_import::{
    ChapterKind, ImportError, ImportedBook, PdfExtract, PdfOutlineEntry, SourceFormat,
    import_pdf_extracted,
};
use serde::Deserialize;

use ChapterKind::{Back, Body, Front};

#[derive(Deserialize)]
struct Fixture {
    title: Option<String>,
    author: Option<String>,
    pages: Vec<String>,
    outline: Vec<Outline>,
}

#[derive(Deserialize)]
struct Outline {
    title: String,
    page_index: u32,
    depth: u32,
}

fn extract(name: &str) -> PdfExtract {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pdf")
        .join(name);
    let f: Fixture =
        serde_json::from_str(&std::fs::read_to_string(path).expect("读夹具")).expect("解析夹具");
    PdfExtract {
        pages: f.pages,
        outline: f
            .outline
            .into_iter()
            .map(|o| PdfOutlineEntry {
                title: o.title,
                page_index: o.page_index,
                depth: o.depth,
            })
            .collect(),
        title: f.title,
        author: f.author,
    }
}

fn import(name: &str) -> ImportedBook {
    import_pdf_extracted(Path::new("/books/样本.pdf"), &extract(name)).expect("组装")
}

fn kinds(book: &ImportedBook) -> Vec<(String, ChapterKind)> {
    book.preview
        .chapters()
        .map(|c| (c.title.clone(), c.chapter_kind))
        .collect()
}

fn titled(v: &[(&str, ChapterKind)]) -> Vec<(String, ChapterKind)> {
    v.iter().map(|(t, k)| (t.to_string(), *k)).collect()
}

fn paras_of(book: &ImportedBook, title: &str) -> Vec<String> {
    let node = book
        .preview
        .chapters()
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("找不到章 {title}"));
    book.chapter_paragraphs(node).to_vec()
}

#[test]
fn zh_with_outline() {
    let book = import("zh_outline.json");
    assert_eq!(book.preview.format, SourceFormat::Pdf);
    assert_eq!(book.preview.title, "山海旧事");
    assert_eq!(book.preview.author.as_deref(), Some("林知远"));
    assert_eq!(book.preview.language.as_code(), "zh");
    assert_eq!(
        kinds(&book),
        titled(&[
            ("正文前", Front),
            ("版权信息", Front),
            ("目录", Front),
            ("第一章 风起", Body),
            ("第二章 云涌", Body),
            ("后记", Back),
        ])
    );
    assert_eq!(
        paras_of(&book, "第一章 风起"),
        [
            "风从山那边吹过来，吹过河岸，吹过屋檐，吹过小镇的每一条街道。",
            "天亮的时候，镇上的人陆续醒来，有人推开窗户，有人生起炉火，炊烟一缕一缕升上去。",
            "阿青站在码头上。",
            "他看着远处的船，一句话也没说。",
        ]
    );
    assert_eq!(paras_of(&book, "后记"), ["这本书写了三年。"]);
    let all = book.paragraphs.join("\n");
    assert!(
        !all.contains("山海旧事\n") && !all.ends_with('6'),
        "页眉、页码应去掉：{all}"
    );
}

#[test]
fn en_with_outline_hyphens_and_headers() {
    let book = import("en_outline.json");
    assert_eq!(book.preview.language.as_code(), "en");
    assert_eq!(
        kinds(&book),
        titled(&[
            ("正文前", Front),
            ("Copyright", Front),
            ("Contents", Front),
            ("Chapter 1: The Bank", Body),
            ("Chapter 2: The Ford", Body),
            ("Afterword", Back),
        ])
    );
    assert_eq!(
        paras_of(&book, "Chapter 1: The Bank"),
        [
            "The water was slow that summer, and the long reeds leaned toward it as if they were listening to something far away. Nobody in the village could remember a quieter year.",
            "It began with a letter.",
            "The letter came on a Tuesday, folded twice and sealed with green wax.",
            "Nobody answered it for a week.",
        ]
    );
    assert_eq!(
        paras_of(&book, "Chapter 2: The Ford"),
        [
            "They crossed at dawn, when the water was lowest.",
            "The far bank was steeper than it looked.",
        ]
    );
}

#[test]
fn zh_without_outline_uses_heading_rules() {
    let book = import("zh_no_outline.json");
    assert_eq!(book.preview.title, "样本", "没有元数据时用文件名");
    assert_eq!(
        kinds(&book),
        titled(&[
            ("正文前", Front),
            ("目录", Front),
            ("第一章 风起", Body),
            ("第二章 云涌", Body),
            ("后记", Back),
        ])
    );
    assert_eq!(paras_of(&book, "第二章 云涌").len(), 2);
}

#[test]
fn scanned_pdf_is_rejected_in_chinese() {
    let err = import_pdf_extracted(Path::new("/books/扫描件.pdf"), &extract("scanned.json"))
        .expect_err("应失败");
    assert!(
        matches!(&err, ImportError::Unsupported(m) if m.contains("这个 PDF 没有文字层（可能是扫描件），暂不支持")),
        "{err:?}"
    );
}

#[test]
fn nested_outline_makes_volumes() {
    let body = |t: &str| format!("{t}\n　　{}", "正文。".repeat(30));
    let pages = vec![body("第一章"), body("第二章"), body("第三章")];
    let outline = vec![
        PdfOutlineEntry {
            title: "第一卷".into(),
            page_index: 0,
            depth: 0,
        },
        PdfOutlineEntry {
            title: "第一章".into(),
            page_index: 0,
            depth: 1,
        },
        PdfOutlineEntry {
            title: "第二章".into(),
            page_index: 1,
            depth: 1,
        },
        PdfOutlineEntry {
            title: "第二卷".into(),
            page_index: 2,
            depth: 0,
        },
        PdfOutlineEntry {
            title: "第三章".into(),
            page_index: 2,
            depth: 1,
        },
    ];
    let book = import_pdf_extracted(
        Path::new("/b/x.pdf"),
        &PdfExtract {
            pages,
            outline,
            title: None,
            author: None,
        },
    )
    .expect("组装");
    assert!(book.preview.has_volumes);
    assert_eq!(book.preview.chapters().count(), 3);
    assert_eq!(paras_of(&book, "第三章"), ["正文。".repeat(30)]);
}

#[test]
fn two_chapters_on_one_page_are_split_at_title_line() {
    let pages = vec!["第一章\n　　甲。\n第二章\n　　乙。".to_string()];
    let outline = vec![
        PdfOutlineEntry {
            title: "第一章".into(),
            page_index: 0,
            depth: 0,
        },
        PdfOutlineEntry {
            title: "第二章".into(),
            page_index: 0,
            depth: 0,
        },
    ];
    let book = import_pdf_extracted(
        Path::new("/b/x.pdf"),
        &PdfExtract {
            pages,
            outline,
            title: None,
            author: None,
        },
    )
    .expect("组装");
    assert_eq!(paras_of(&book, "第一章"), ["甲。"]);
    assert_eq!(paras_of(&book, "第二章"), ["乙。"]);
}

#[test]
fn outline_page_out_of_range_is_ignored_with_warning() {
    let pages = vec!["第一章\n　　甲。".to_string()];
    let outline = vec![
        PdfOutlineEntry {
            title: "第一章".into(),
            page_index: 0,
            depth: 0,
        },
        PdfOutlineEntry {
            title: "坏书签".into(),
            page_index: 99,
            depth: 0,
        },
    ];
    let book = import_pdf_extracted(
        Path::new("/b/x.pdf"),
        &PdfExtract {
            pages,
            outline,
            title: None,
            author: None,
        },
    )
    .expect("组装");
    assert_eq!(paras_of(&book, "第一章"), ["甲。"]);
    assert!(
        book.preview
            .warnings
            .iter()
            .any(|w| w.message.contains("坏书签"))
    );
}

fn pages_only(pages: Vec<String>) -> PdfExtract {
    PdfExtract {
        pages,
        outline: Vec::new(),
        title: None,
        author: None,
    }
}

#[test]
fn scan_with_only_a_text_copyright_page_is_rejected() {
    let mut pages = vec![String::new(); 40];
    // 旧规则只看平均每页字数（≥ 2）；这一页的字数足以让平均值过线。
    pages[1] =
        "山海旧事\nISBN 978-7-0000-0000-0\n版权所有 侵权必究\n出版：某某出版社 2026 年第 1 版\n"
            .repeat(4);
    let err =
        import_pdf_extracted(Path::new("扫描件.pdf"), &pages_only(pages)).expect_err("应失败");
    assert_eq!(
        err,
        ImportError::Unsupported("这个 PDF 没有文字层（可能是扫描件），暂不支持".into())
    );
}

#[test]
fn many_pages_without_text_give_a_warning() {
    let body = "第一章 风起\n风从山那边吹过来，小镇醒了。阿青站在码头上，看着船慢慢靠岸。";
    let pages: Vec<String> = (0..10)
        .map(|i| {
            if i % 3 == 0 {
                String::new()
            } else {
                body.to_string()
            }
        })
        .collect();
    let book = import_pdf_extracted(Path::new("半扫描.pdf"), &pages_only(pages)).expect("组装");
    assert!(
        book.preview
            .warnings
            .iter()
            .any(|w| w.message.contains("页没有文字")),
        "{:?}",
        book.preview.warnings
    );
}
