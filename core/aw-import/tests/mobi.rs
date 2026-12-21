// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! MOBI / AZW3 导入。样本都由 `common::mobi` 现场生成（自制文字，不含任何出版物内容）。

mod common;

use std::path::PathBuf;

use aw_import::{ChapterKind, ImportError, ImportedBook, NodeKind, SourceFormat, open_source};
use common::mobi::{MobiBook, mtoc, pdb};

use ChapterKind::{Back, Body, Front};

fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = dir.path().join(name);
    std::fs::write(&p, bytes).expect("写文件");
    (dir, p)
}

fn open(name: &str, bytes: &[u8]) -> ImportedBook {
    let (_d, p) = write(name, bytes);
    open_source(&p).expect("导入")
}

fn open_err(name: &str, bytes: &[u8]) -> ImportError {
    let (_d, p) = write(name, bytes);
    open_source(&p).expect_err("应失败")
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

/// 中文样本：封面、版权页、目录、三章（正文足够长、跨多个 4096 字节记录）、后记。
fn zh_book() -> MobiBook {
    let long = |s: &str| format!("<p>{}</p>", s.repeat(400));
    MobiBook::new("山海旧事", "林知远", "zh")
        .body(r#"<div id="cover"><img recindex="00001"/></div>"#)
        .body(r#"<div id="copy"><p>山海旧事</p><p>ISBN 978-7-0000-0000-0</p><p>版权所有 侵权必究</p></div>"#)
        .body(r#"<div id="toc"><p>第一章 风起 …… 1</p><p>第二章 云涌 …… 9</p><p>第三章 归来 …… 17</p></div>"#)
        .body(&format!(
            r#"<h2 id="c1">第一章 风起</h2>{}<p>山那边的风，<b>吹了一夜</b>。</p>"#,
            long("风从山那边吹过来。")
        ))
        .body(&format!(r#"<h2 id="c2">第二章 云涌</h2>{}"#, long("云压得很低。")))
        .body(&format!(r#"<h2 id="c3">第三章 归来</h2>{}"#, long("他回来了。")))
        .body(r#"<h2 id="after">后记</h2><p>这本书写了三年。</p>"#)
        .toc(vec![
            mtoc("书讯", 0, "copy"),
            mtoc("篇目", 0, "toc"),
            mtoc("第一章 风起", 0, "c1"),
            mtoc("第二章 云涌", 0, "c2"),
            mtoc("第三章 归来", 0, "c3"),
            mtoc("后记", 0, "after"),
        ])
}

fn en_book() -> MobiBook {
    let long = |s: &str| format!("<p>{}</p>", s.repeat(300));
    MobiBook::new("The Quiet River", "Ada North", "en")
        .body(r#"<div id="rights"><p>Copyright 2026 Ada North. All rights reserved.</p></div>"#)
        .body(r#"<div id="ded"><p>For my brother.</p></div>"#)
        .body(r#"<div id="toc"><p>Chapter 1 The Bank 1</p><p>Chapter 2 The Ford 12</p></div>"#)
        .body(&format!(
            r#"<h1 id="c1">The Bank</h1>{}"#,
            long("The water was slow. ")
        ))
        .body(&format!(
            r#"<h1 id="c2">The Ford</h1>{}"#,
            long("They crossed at dawn. ")
        ))
        .body(r#"<h1 id="ack">Acknowledgments</h1><p>Thanks to everyone.</p>"#)
        .toc(vec![
            mtoc("Rights", 0, "rights"),
            mtoc("Dedication", 0, "ded"),
            mtoc("Contents", 0, "toc"),
            mtoc("The Bank", 0, "c1"),
            mtoc("The Ford", 0, "c2"),
            mtoc("Acknowledgments", 0, "ack"),
        ])
}

fn zh_expected() -> Vec<(String, ChapterKind)> {
    titled(&[
        ("书讯", Front),
        ("篇目", Front),
        ("第一章 风起", Body),
        ("第二章 云涌", Body),
        ("第三章 归来", Body),
        ("后记", Back),
    ])
}

fn en_expected() -> Vec<(String, ChapterKind)> {
    titled(&[
        ("Rights", Front),
        ("Dedication", Front),
        ("Contents", Front),
        ("The Bank", Body),
        ("The Ford", Body),
        ("Acknowledgments", Back),
    ])
}

fn check_zh(book: &ImportedBook) {
    assert_eq!(book.preview.title, "山海旧事");
    assert_eq!(book.preview.author.as_deref(), Some("林知远"));
    assert_eq!(book.preview.language.as_code(), "zh");
    assert_eq!(kinds(book), zh_expected());
    let c1 = paras_of(book, "第一章 风起");
    assert_eq!(c1.len(), 2, "章标题去重后剩两段：{c1:?}");
    assert_eq!(c1[0], "风从山那边吹过来。".repeat(400));
    assert_eq!(c1[1], "山那边的风，吹了一夜。");
    assert_eq!(paras_of(book, "后记"), ["这本书写了三年。"]);
    // 封面页（只有图）在目录之前，归入“正文前”被丢弃或判前置，不能出现在正文里
    assert!(
        book.preview
            .chapters()
            .all(|c| c.chapter_kind != Body || c.title.starts_with('第'))
    );
}

#[test]
fn zh_mobi6() {
    let mut b = zh_book();
    b.cover = Some(b"\xFF\xD8\xFF\xE0cover".to_vec());
    let book = open("山海旧事.mobi", &b.mobi6());
    assert_eq!(book.preview.format, SourceFormat::Mobi);
    check_zh(&book);
    assert_eq!(
        book.preview.cover.as_deref(),
        Some(&b"\xFF\xD8\xFF\xE0cover"[..])
    );
}

#[test]
fn zh_azw3() {
    let book = open("山海旧事.azw3", &zh_book().azw3());
    assert_eq!(book.preview.format, SourceFormat::Azw3);
    check_zh(&book);
}

#[test]
fn en_mobi6_and_azw3() {
    for (name, bytes) in [
        ("river.mobi", en_book().mobi6()),
        ("river.azw3", en_book().azw3()),
    ] {
        let book = open(name, &bytes);
        assert_eq!(book.preview.title, "The Quiet River", "{name}");
        assert_eq!(book.preview.language.as_code(), "en", "{name}");
        assert_eq!(kinds(&book), en_expected(), "{name}");
        assert_eq!(
            paras_of(&book, "The Bank"),
            ["The water was slow. ".repeat(300).trim_end()],
            "{name}"
        );
    }
}

#[test]
fn uncompressed_text() {
    let mut b = en_book();
    b.compression = 1;
    assert_eq!(kinds(&open("plain.mobi", &b.mobi6())), en_expected());
}

#[test]
fn nested_toc_makes_volumes() {
    let b = MobiBook::new("书", "某", "zh")
        .body(r#"<h1 id="v1">第一卷</h1><h2 id="a">第一章</h2><p>甲。</p><h2 id="b">第二章</h2><p>乙。</p>"#)
        .body(r#"<h1 id="v2">第二卷</h1><h2 id="c">第三章</h2><p>丙。</p>"#)
        .toc(vec![
            mtoc("第一卷", 0, "v1"),
            mtoc("第一章", 1, "a"),
            mtoc("第二章", 1, "b"),
            mtoc("第二卷", 0, "v2"),
            mtoc("第三章", 1, "c"),
        ]);
    for (name, bytes) in [("v.mobi", b.mobi6()), ("v.azw3", b.azw3())] {
        let book = open(name, &bytes);
        let vols: Vec<_> = book
            .preview
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Volume)
            .map(|n| n.title.clone())
            .collect();
        assert_eq!(vols, ["第一卷", "第二卷"], "{name}");
        assert_eq!(paras_of(&book, "第三章"), ["丙。"], "{name}");
    }
}

#[test]
fn no_ncx_splits_by_headings() {
    let b = MobiBook::new("书", "某", "zh")
        .body("<p>ISBN 978-7-0000-0000-0</p>")
        .body("<h2>第一章 风起</h2><p>风来了。</p>")
        .body("<h2>第二章 云涌</h2><p>云来了。</p>");
    let book = open("n.mobi", &b.mobi6());
    assert_eq!(
        kinds(&book),
        titled(&[
            ("正文前", Front),
            ("第一章 风起", Body),
            ("第二章 云涌", Body)
        ])
    );
}

#[test]
fn drm_is_rejected_in_chinese() {
    let mut b = zh_book();
    b.encryption = 2;
    let err = open_err("drm.azw3", &b.mobi6());
    assert_eq!(err, ImportError::Protected);
    assert!(err.to_string().contains("这本书有 DRM 版权保护，无法导入"));
}

#[test]
fn huff_compression_is_reported() {
    let mut b = zh_book();
    b.compression = 17480;
    let err = open_err("huff.mobi", &b.mobi6());
    assert!(
        matches!(&err, ImportError::Unsupported(m) if m.contains("暂不支持此压缩方式")),
        "{err:?}"
    );
}

#[test]
fn topaz_is_reported() {
    let err = open_err("old.azw", b"TPZ0\x00\x00\x00\x00 not really topaz");
    assert!(
        matches!(&err, ImportError::Unsupported(m) if m.contains("Topaz")),
        "{err:?}"
    );
}

#[test]
fn azw_that_is_plain_mobi_still_opens() {
    let book = open("plain.azw", &en_book().mobi6());
    assert_eq!(kinds(&book), en_expected());
}

#[test]
fn garbage_is_corrupt_not_panic() {
    for bytes in [
        b"hello".to_vec(),
        pdb("x", &[vec![0; 4]]),
        pdb(
            "x",
            &[{
                let mut r0 = vec![0u8; 16];
                r0[1] = 2; // PalmDOC
                r0[8..10].copy_from_slice(&5u16.to_be_bytes()); // 5 条正文记录，但并不存在
                r0
            }],
        ),
    ] {
        let err = open_err("bad.mobi", &bytes);
        assert!(matches!(err, ImportError::Corrupt(_)), "{err:?}");
    }
    // 截断任意位置都不能 panic
    let full = zh_book().azw3();
    for cut in (0..full.len()).step_by(997) {
        let (_d, p) = write("cut.azw3", &full[..cut]);
        let _ = open_source(&p);
    }
}

/// 本机可选：`AW_SAMPLE_MOBI` 指向一本真实的 MOBI（最好是 MOBI6 + KF8 组合文件）。
#[test]
#[ignore = "需要设置 AW_SAMPLE_MOBI"]
fn local_sample_mobi() {
    let Ok(path) = std::env::var("AW_SAMPLE_MOBI") else {
        return;
    };
    let started = std::time::Instant::now();
    let book = open_source(std::path::Path::new(&path)).expect("导入真实样本");
    let chapters: Vec<_> = book.preview.chapters().collect();
    eprintln!(
        "{}：{} 章，{:?}，前 5 章：{:?}",
        book.preview.title,
        chapters.len(),
        started.elapsed(),
        chapters
            .iter()
            .take(5)
            .map(|c| (&c.title, c.chapter_kind))
            .collect::<Vec<_>>()
    );
    assert!(chapters.len() > 10);
    assert!(
        chapters
            .iter()
            .filter(|c| c.chapter_kind == Body)
            .all(|c| c.char_count > 0)
    );
}

#[test]
fn image_only_heading_does_not_swallow_the_next_paragraph() {
    let b = MobiBook::new("书", "某", "zh")
        .body(r#"<h2>第一章 风起</h2><p>风来了。</p>"#)
        .body(r#"<h2><img recindex="00001"/></h2><p>插图后的第一段正文。</p><p>第二段。</p>"#)
        .body(r#"<h2>第二章 云涌</h2><p>云来了。</p>"#);
    let book = open("img.mobi", &b.mobi6());
    let all = book.paragraphs.join("\n");
    assert!(all.contains("插图后的第一段正文。"), "{:?}", kinds(&book));
}

#[test]
fn sloppy_html_late_in_a_long_book_is_not_cut_off() {
    // 早期 Mobipocket 的 HTML 常有不配对的结束标签、不带引号的属性、裸 &；整本书是一个文档，
    // 这些写法不能让后半本丢失（回归用例）。
    let mut b = MobiBook::new("书", "某", "zh");
    let mut toc = Vec::new();
    for i in 1..=120 {
        b = b.body(&format!(
            r#"<h2 id="c{i}">第{i}章</h2><p><font size=3>第{i}章的正文</font></b>，A&B <i>强调</p>。</p>"#
        ));
        toc.push(mtoc(&format!("第{i}章"), 0, &format!("c{i}")));
    }
    let book = open("sloppy.mobi", &b.toc(toc).mobi6());
    let all = book.paragraphs.join("\n");
    assert!(
        all.contains("第120章的正文"),
        "后半本丢了：{} 段",
        book.paragraphs.len()
    );
}
