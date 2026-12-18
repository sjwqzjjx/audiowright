// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! EPUB 导入预览。测试 EPUB 都在这里现场生成。

mod common;

use aw_import::{ChapterKind, ImportError, ImportedBook, NodeKind, SourceFormat, open_source};
use aw_text::Lang;
use common::{EpubBuilder, leaf, toc};

fn open(builder: &EpubBuilder) -> ImportedBook {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("book.epub");
    builder.write(&path);
    open_source(&path).expect("导入 EPUB")
}

fn chapter_titles(book: &ImportedBook) -> Vec<String> {
    book.preview.chapters().map(|n| n.title.clone()).collect()
}

fn volume_titles(book: &ImportedBook) -> Vec<String> {
    book.preview
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .map(|n| n.title.clone())
        .collect()
}

fn paras_of(book: &ImportedBook, title: &str) -> Vec<String> {
    let node = book
        .preview
        .chapters()
        .find(|n| n.title == title)
        .expect("找到章");
    book.chapter_paragraphs(node).to_vec()
}

fn two_volume_book() -> EpubBuilder {
    EpubBuilder::new("测试书")
        .author("某作者")
        .file("v1.xhtml", r#"<div><img src="img/v1.jpg"/></div>"#)
        .file(
            "c1.xhtml",
            "<h2>第一章 惊蛰</h2><p>第一段。</p><p>第二段。</p>",
        )
        .file("c2.xhtml", "<p>第二章正文。</p>")
        .file("v2.xhtml", "")
        .file("c3.xhtml", "<p>第三章正文。</p>")
        .image("img/v1.jpg", b"JPEGV1")
        .image("img/cover.jpg", b"JPEGCOVER")
        .cover("img/cover.jpg")
}

fn two_volume_toc() -> Vec<common::Toc> {
    vec![
        toc(
            "第一卷",
            Some("v1.xhtml"),
            vec![leaf("第一章 惊蛰", "c1.xhtml"), leaf("第二章", "c2.xhtml")],
        ),
        toc("第二卷", Some("v2.xhtml"), vec![leaf("第三章", "c3.xhtml")]),
    ]
}

#[test]
fn epub3_nav_two_levels() {
    let book = open(&two_volume_book().nav(two_volume_toc()));
    let p = &book.preview;
    assert_eq!(p.format, SourceFormat::Epub);
    assert_eq!(p.title, "测试书");
    assert_eq!(p.author.as_deref(), Some("某作者"));
    assert_eq!(p.language, Lang::Zh);
    assert_eq!(p.cover.as_deref(), Some(&b"JPEGCOVER"[..]));
    assert!(p.has_volumes);
    assert_eq!(volume_titles(&book), vec!["第一卷", "第二卷"]);
    assert_eq!(
        chapter_titles(&book),
        vec!["第一章 惊蛰", "第二章", "第三章"]
    );
    assert_eq!(paras_of(&book, "第一章 惊蛰"), vec!["第一段。", "第二段。"]);
    let c1 = p
        .nodes
        .iter()
        .find(|n| n.title == "第一章 惊蛰")
        .expect("章");
    assert_eq!(c1.source_ref.as_deref(), Some("c1.xhtml"));
    let v1 = &p.nodes[0];
    assert_eq!(c1.parent, Some(v1.id));
    assert_eq!(v1.cover.as_deref(), Some(&b"JPEGV1"[..]));
}

#[test]
fn epub2_ncx() {
    let book = open(&two_volume_book().ncx(two_volume_toc()));
    assert_eq!(volume_titles(&book), vec!["第一卷", "第二卷"]);
    assert_eq!(
        chapter_titles(&book),
        vec!["第一章 惊蛰", "第二章", "第三章"]
    );
}

#[test]
fn nav_preferred_over_ncx() {
    let book = open(
        &two_volume_book()
            .nav(two_volume_toc())
            .ncx(vec![leaf("只有一章", "c1.xhtml")]),
    );
    assert_eq!(chapter_titles(&book).len(), 3);
}

#[test]
fn no_toc_uses_spine() {
    let book = open(
        &EpubBuilder::new("无目录")
            .file("a.xhtml", "<h1>开头</h1><p>甲。</p>")
            .file("b.xhtml", "<p>乙。</p>"),
    );
    assert!(!book.preview.has_volumes);
    assert_eq!(chapter_titles(&book), vec!["开头", "第 2 章"]);
    assert_eq!(paras_of(&book, "开头"), vec!["甲。"]);
}

#[test]
fn multi_anchor_split() {
    let body =
        r#"<h2 id="a">第一章</h2><p>甲一。</p><p>甲二。</p><h2 id="b">第二章</h2><p>乙一。</p>"#;
    let book = open(&EpubBuilder::new("锚点").file("all.xhtml", body).nav(vec![
        leaf("第一章", "all.xhtml#a"),
        leaf("第二章", "all.xhtml#b"),
    ]));
    assert_eq!(paras_of(&book, "第一章"), vec!["甲一。", "甲二。"]);
    assert_eq!(paras_of(&book, "第二章"), vec!["乙一。"]);
}

#[test]
fn three_level_toc_merges_titles() {
    let book = open(
        &EpubBuilder::new("三层")
            .file("c1.xhtml", "<p>一。</p>")
            .file("c2.xhtml", "<p>二。</p>")
            .file("s1.xhtml", "<p>节内容。</p>")
            .nav(vec![toc(
                "第一部",
                None,
                vec![toc(
                    "卷一",
                    None,
                    vec![
                        leaf("第一章", "c1.xhtml"),
                        toc("第二章", Some("c2.xhtml"), vec![leaf("第一节", "s1.xhtml")]),
                    ],
                )],
            )]),
    );
    assert_eq!(volume_titles(&book), vec!["第一部 · 卷一"]);
    assert_eq!(chapter_titles(&book), vec!["第一章", "第二章"]);
    // 第四层并进上一级章
    assert_eq!(paras_of(&book, "第二章"), vec!["二。", "节内容。"]);
}

#[test]
fn empty_volume_cover_page() {
    let book = open(&two_volume_book().nav(two_volume_toc()));
    let v2 = book
        .preview
        .nodes
        .iter()
        .find(|n| n.title == "第二卷")
        .expect("卷");
    assert_eq!(v2.kind, NodeKind::Volume);
    assert!(v2.cover.is_none());
    // 封面页本身不生成章
    assert!(!chapter_titles(&book).iter().any(|t| t.contains("卷")));
}

#[test]
fn volume_with_own_text_gets_chapter() {
    let book = open(
        &EpubBuilder::new("卷有正文")
            .file("v1.xhtml", "<p>卷首语。</p>")
            .file("c1.xhtml", "<p>正文。</p>")
            .nav(vec![toc(
                "第一卷",
                Some("v1.xhtml"),
                vec![leaf("第一章", "c1.xhtml")],
            )]),
    );
    assert_eq!(chapter_titles(&book), vec!["第一卷", "第一章"]);
    assert_eq!(paras_of(&book, "第一卷").len(), 1);
}

#[test]
fn front_matter_info() {
    let book = open(
        &EpubBuilder::new("前置")
            .file("info.xhtml", "<p>作者：某某</p>")
            .file("c1.xhtml", "<p>正文。</p>")
            .file("after.xhtml", "<p>谢谢。</p>")
            .nav(vec![
                leaf("作品信息", "info.xhtml"),
                leaf("第一章", "c1.xhtml"),
                leaf("后记", "after.xhtml"),
            ]),
    );
    let kinds: Vec<(ChapterKind, bool)> = book
        .preview
        .chapters()
        .map(|n| (n.chapter_kind, n.narrate))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (ChapterKind::Front, false),
            (ChapterKind::Body, true),
            (ChapterKind::Back, false)
        ]
    );
}

#[test]
fn untargeted_spine_goes_to_previous() {
    let book = open(
        &EpubBuilder::new("续页")
            .file("c1.xhtml", "<p>一。</p>")
            .file("c1b.xhtml", "<p>一续。</p>")
            .file("c2.xhtml", "<p>二。</p>")
            .nav(vec![leaf("第一章", "c1.xhtml"), leaf("第二章", "c2.xhtml")]),
    );
    assert_eq!(paras_of(&book, "第一章"), vec!["一。", "一续。"]);
}

#[test]
fn title_paragraph_deduped() {
    let book = open(
        &EpubBuilder::new("去重")
            .file("c1.xhtml", "<h1>第一章　惊蛰</h1><p>正文\n第二行。</p>")
            .nav(vec![leaf("第一章 惊蛰", "c1.xhtml")]),
    );
    assert_eq!(paras_of(&book, "第一章 惊蛰"), vec!["正文第二行。"]);
}

#[test]
fn ruby_and_script_dropped() {
    let body = "<p>他叫<ruby>龘<rt>dá</rt></ruby>。<script>alert(1)</script></p><p>A&amp;B&nbsp;C&#x4E2D;&hellip;</p><div>块<br/>换行</div>";
    let book = open(
        &EpubBuilder::new("清理")
            .file("c1.xhtml", body)
            .nav(vec![leaf("第一章", "c1.xhtml")]),
    );
    assert_eq!(
        paras_of(&book, "第一章"),
        vec!["他叫龘。", "A&B C中…", "块", "换行"]
    );
}

#[test]
fn nav_href_to_missing_file_is_tolerated() {
    let book = open(
        &EpubBuilder::new("坏链接")
            .file("c1.xhtml", "<p>一。</p>")
            .nav(vec![
                leaf("第一章", "c1.xhtml"),
                leaf("不存在", "missing.xhtml#x"),
            ]),
    );
    assert_eq!(chapter_titles(&book), vec!["第一章"]);
    assert!(
        book.preview
            .warnings
            .iter()
            .any(|w| w.message.contains("不存在"))
    );
}

#[test]
fn english_book_language() {
    let book = open(
        &EpubBuilder::new("English")
            .language("en-US")
            .file("c1.xhtml", "<p>Call me Ishmael.</p>")
            .nav(vec![leaf("Chapter 1", "c1.xhtml")]),
    );
    assert_eq!(book.preview.language, Lang::En);
}

#[test]
fn corrupt_zip_errors() {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("bad.epub");
    std::fs::write(&path, b"not a zip").expect("写文件");
    assert!(matches!(open_source(&path), Err(ImportError::Corrupt(_))));
}

#[test]
fn deterministic_epub() {
    let a = open(&two_volume_book().nav(two_volume_toc()));
    let b = open(&two_volume_book().nav(two_volume_toc()));
    assert_eq!(a.preview.nodes, b.preview.nodes);
}

/// 卷没有单独的卷首页，卷的目录项直接指向第一章的文件（网文 EPUB 常见）。
fn shared_href_book() -> EpubBuilder {
    EpubBuilder::new("共享链接")
        .file("c1.xhtml", "<h2>第一章 甲</h2><p>甲正文。</p>")
        .file("c2.xhtml", "<p>乙正文。</p>")
        .file("c3.xhtml", "<p>丙正文。</p>")
}

fn shared_href_toc() -> Vec<common::Toc> {
    vec![
        toc(
            "第一卷",
            Some("c1.xhtml"),
            vec![leaf("第一章 甲", "c1.xhtml"), leaf("第二章 乙", "c2.xhtml")],
        ),
        toc(
            "第二卷",
            Some("c3.xhtml"),
            vec![leaf("第三章 丙", "c3.xhtml")],
        ),
    ]
}

#[test]
fn volume_and_first_chapter_share_href() {
    for book in [
        open(&shared_href_book().nav(shared_href_toc())),
        open(&shared_href_book().ncx(shared_href_toc())),
    ] {
        assert_eq!(volume_titles(&book), vec!["第一卷", "第二卷"]);
        assert_eq!(
            chapter_titles(&book),
            vec!["第一章 甲", "第二章 乙", "第三章 丙"]
        );
        assert_eq!(paras_of(&book, "第一章 甲"), vec!["甲正文。"]);
        assert!(
            !book
                .preview
                .warnings
                .iter()
                .any(|w| w.message.contains("没有正文")),
            "不应有空章警告：{:?}",
            book.preview.warnings
        );
    }
}

fn encryption_xml(algorithm: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#"><enc:EncryptedData><enc:EncryptionMethod Algorithm="{algorithm}"/><enc:CipherData><enc:CipherReference URI="OEBPS/c1.xhtml"/></enc:CipherData></enc:EncryptedData></encryption>"#
    )
    .into_bytes()
}

fn open_result(builder: &EpubBuilder) -> Result<ImportedBook, ImportError> {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("book.epub");
    builder.write(&path);
    open_source(&path)
}

fn drm_book() -> EpubBuilder {
    EpubBuilder::new("加密")
        .file("c1.xhtml", "<p>正文。</p>")
        .nav(vec![leaf("第一章", "c1.xhtml")])
}

#[test]
fn drm_encrypted_epub_rejected() {
    let aes = drm_book().raw(
        "META-INF/encryption.xml",
        &encryption_xml("http://www.w3.org/2001/04/xmlenc#aes128-cbc"),
    );
    let rights = drm_book().raw("META-INF/rights.xml", b"<rights/>");
    let sinf = drm_book().raw("META-INF/sinf.xml", b"<fairplay/>");
    for b in [aes, rights, sinf] {
        match open_result(&b) {
            Err(ImportError::Protected) => {}
            other => panic!("应识别为 DRM：{:?}", other.map(|b| b.preview.title)),
        }
    }
    assert!(ImportError::Protected.to_string().contains("DRM"));
}

#[test]
fn font_obfuscation_is_not_drm() {
    for alg in [
        "http://www.idpf.org/2008/embedding",
        "http://ns.adobe.com/pdf/enc#RC",
    ] {
        let b = drm_book().raw("META-INF/encryption.xml", &encryption_xml(alg));
        let book = open_result(&b).expect("字体混淆不算 DRM");
        assert_eq!(chapter_titles(&book), vec!["第一章"]);
    }
}

#[test]
fn bare_ampersand_keeps_following_text() {
    let body = "<p>AT&T 公司。</p><p>第二段。</p><p>R&D 部门&nbsp 好。</p><p>结尾。</p>";
    let book = open(
        &EpubBuilder::new("裸 &amp;")
            .file("c1.xhtml", body)
            .nav(vec![leaf("第一章", "c1.xhtml")]),
    );
    let paras = paras_of(&book, "第一章");
    assert_eq!(paras[0], "AT&T 公司。");
    assert_eq!(paras[1], "第二段。");
    assert!(paras[2].starts_with("R&D 部门"), "{paras:?}");
    assert_eq!(paras.last().map(String::as_str), Some("结尾。"));
}

#[test]
fn image_only_epub_is_rejected() {
    let b = EpubBuilder::new("绘本")
        .file("p1.xhtml", r#"<div><img src="img/1.jpg"/></div>"#)
        .file("p2.xhtml", r#"<div><img src="img/2.jpg"/></div>"#)
        .image("img/1.jpg", b"JPEG1")
        .image("img/2.jpg", b"JPEG2")
        .nav(vec![leaf("第一页", "p1.xhtml"), leaf("第二页", "p2.xhtml")]);
    match open_result(&b) {
        Err(ImportError::Corrupt(msg)) => assert!(msg.contains("图片"), "{msg}"),
        other => panic!("纯图片书应报错：{:?}", other.map(|b| b.preview.nodes.len())),
    }
}
