// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! EPUB 的前置 / 后置页：epub:type、guide、landmarks、封面图、内容特征。

mod common;

use aw_import::{ChapterKind, ImportedBook, open_source};
use common::{EpubBuilder, leaf};

use ChapterKind::{Back, Body, Front};

fn open(b: &EpubBuilder) -> ImportedBook {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("book.epub");
    b.write(&path);
    open_source(&path).expect("导入")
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

fn long(text: &str) -> String {
    format!("<p>{}</p>", text.repeat(800))
}

#[test]
fn epub_type_marks_front_without_keyword() {
    let b = EpubBuilder::new("山海旧事")
        .file(
            "a.xhtml",
            r#"<section epub:type="copyright-page"><p>本书由作者自行整理，欢迎转载。</p></section>"#,
        )
        .file("b.xhtml", &long("风起了。"))
        .file(
            "c.xhtml",
            r#"<section epub:type="colophon"><p>排版说明。</p></section>"#,
        )
        .nav(vec![
            leaf("说明", "a.xhtml"),
            leaf("风起", "b.xhtml"),
            leaf("尾页", "c.xhtml"),
        ]);
    let book = open(&b);
    assert_eq!(
        kinds(&book),
        titled(&[("说明", Front), ("风起", Body), ("尾页", Back)])
    );
    assert!(
        book.preview
            .chapters()
            .all(|c| c.narrate == (c.chapter_kind == Body))
    );
}

#[test]
fn landmarks_mark_front() {
    let b = EpubBuilder::new("山海旧事")
        .file("d.xhtml", "<p>给 A 的一句话。</p>")
        .file("b.xhtml", &long("风起了。"))
        .nav(vec![leaf("给 A", "d.xhtml"), leaf("风起", "b.xhtml")])
        .landmark("dedication", "d.xhtml")
        .landmark("bodymatter", "b.xhtml");
    assert_eq!(kinds(&open(&b)), titled(&[("给 A", Front), ("风起", Body)]));
}

#[test]
fn guide_marks_front_and_text_start() {
    let b = EpubBuilder::new("山海旧事")
        .file("c.xhtml", "<p>本书无特别说明。</p>")
        .file("s.xhtml", "<p>某某出版社的人走了进来。</p>")
        .file("b.xhtml", &long("风起了。"))
        .ncx(vec![
            leaf("说明", "c.xhtml"),
            leaf("开端", "s.xhtml"),
            leaf("风起", "b.xhtml"),
        ])
        .guide("copyright-page", "c.xhtml")
        .guide("text", "s.xhtml");
    let book = open(&b);
    assert_eq!(
        kinds(&book),
        titled(&[("说明", Front), ("开端", Body), ("风起", Body)])
    );
    // guide 说正文从“开端”开始：它不能因为“出版社”被提示成可能的前置页
    assert!(book.preview.chapters().all(|c| !c.maybe_front));
}

#[test]
fn bodymatter_body_never_front_by_content() {
    let b = EpubBuilder::new("山海旧事")
        .file(
            "a.xhtml",
            r#"<section epub:type="bodymatter chapter"><p>ISBN 是他口袋里那张纸上的字。</p></section>"#,
        )
        .file("b.xhtml", &long("风起了。"))
        .nav(vec![leaf("序幕", "a.xhtml"), leaf("风起", "b.xhtml")]);
    assert_eq!(kinds(&open(&b)), titled(&[("序幕", Body), ("风起", Body)]));
}

/// 中文样本：封面（只有图）、书名页、版权页、目录、三章正文、后记。
fn zh_sample() -> EpubBuilder {
    EpubBuilder::new("山海旧事")
        .author("林知远")
        .image("cover.jpg", b"\xFF\xD8\xFF\xE0fakejpeg")
        .cover("cover.jpg")
        .file("cover.xhtml", r#"<div><img src="cover.jpg" alt=""/></div><p>山海旧事</p>"#)
        .file("title.xhtml", "<h1>山海旧事</h1><p>林知远 著</p>")
        .file(
            "copy.xhtml",
            "<p>山海旧事</p><p>作者：林知远</p><p>ISBN 978-7-0000-0000-0</p><p>定价：45.00元</p><p>版权所有 侵权必究</p>",
        )
        .file(
            "toc.xhtml",
            "<h2>篇目</h2><p>第一章 风起 …… 1</p><p>第二章 云涌 …… 9</p><p>第三章 归来 …… 17</p><p>后记 …… 25</p>",
        )
        .file("c1.xhtml", &format!("<h2>第一章 风起</h2>{}", long("风从山那边吹过来。")))
        .file("c2.xhtml", &format!("<h2>第二章 云涌</h2>{}", long("云压得很低。")))
        .file("c3.xhtml", &format!("<h2>第三章 归来</h2>{}", long("他回来了。")))
        .file("after.xhtml", "<h2>后记</h2><p>这本书写了三年。</p>")
        .nav(vec![
            leaf("封面", "cover.xhtml"),
            leaf("山海旧事", "title.xhtml"),
            leaf("书讯", "copy.xhtml"),
            leaf("篇目", "toc.xhtml"),
            leaf("第一章 风起", "c1.xhtml"),
            leaf("第二章 云涌", "c2.xhtml"),
            leaf("第三章 归来", "c3.xhtml"),
            leaf("后记", "after.xhtml"),
        ])
}

#[test]
fn zh_sample_front_and_back() {
    let book = open(&zh_sample());
    let k = kinds(&book);
    assert_eq!(
        k,
        titled(&[
            ("封面", Front),
            ("山海旧事", Front),
            ("书讯", Front),
            ("篇目", Front),
            ("第一章 风起", Body),
            ("第二章 云涌", Body),
            ("第三章 归来", Body),
            ("后记", Back),
        ])
    );
}

#[test]
fn en_sample_front_and_back() {
    let b = EpubBuilder::new("The Quiet River")
        .author("Ada North")
        .language("en")
        .image("cover.jpg", b"\xFF\xD8\xFF\xE0fakejpeg")
        .file("cover.xhtml", r#"<div><img src="cover.jpg" alt="cover"/></div>"#)
        .file(
            "rights.xhtml",
            "<p>The Quiet River</p><p>Copyright 2026 Ada North. All rights reserved.</p><p>First published 2026.</p>",
        )
        .file("ded.xhtml", "<p>For my brother.</p>")
        .file(
            "toc.xhtml",
            "<p>Chapter 1 The Bank 1</p><p>Chapter 2 The Ford 12</p><p>Chapter 3 The Sea 30</p>",
        )
        .file("c1.xhtml", &long("The water was slow. "))
        .file("c2.xhtml", &long("They crossed at dawn. "))
        .file("c3.xhtml", &long("The sea was grey. "))
        .file("ack.xhtml", "<p>Thanks to everyone.</p>")
        .file("about.xhtml", "<p>Ada North lives by a river.</p>")
        .nav(vec![
            leaf("Cover", "cover.xhtml"),
            leaf("Rights", "rights.xhtml"),
            leaf("Dedication", "ded.xhtml"),
            leaf("In This Book", "toc.xhtml"),
            leaf("The Bank", "c1.xhtml"),
            leaf("The Ford", "c2.xhtml"),
            leaf("The Sea", "c3.xhtml"),
            leaf("Acknowledgments", "ack.xhtml"),
            leaf("About the Author", "about.xhtml"),
        ]);
    let book = open(&b);
    assert_eq!(
        kinds(&book),
        titled(&[
            ("Rights", Front),
            ("Dedication", Front),
            ("In This Book", Front),
            ("The Bank", Body),
            ("The Ford", Body),
            ("The Sea", Body),
            ("Acknowledgments", Back),
            ("About the Author", Back),
        ])
    );
}

#[test]
fn epigraph_inside_a_chapter_does_not_make_it_back_matter() {
    let epigraph = |n: &str| {
        format!(
            r#"<section epub:type="chapter"><div epub:type="epigraph"><p>山不在高。</p></div><h2>{n}</h2>{}</section>"#,
            long("他回来了。")
        )
    };
    let b = EpubBuilder::new("山海旧事")
        .file(
            "c1.xhtml",
            &format!("<h2>第一章 风起</h2>{}", long("风起了。")),
        )
        .file("c2.xhtml", &epigraph("第二章 云涌"))
        .file("c3.xhtml", &epigraph("第三章 归来"))
        .nav(vec![
            leaf("第一章 风起", "c1.xhtml"),
            leaf("第二章 云涌", "c2.xhtml"),
            leaf("第三章 归来", "c3.xhtml"),
        ]);
    let book = open(&b);
    assert_eq!(
        kinds(&book),
        titled(&[
            ("第一章 风起", Body),
            ("第二章 云涌", Body),
            ("第三章 归来", Body)
        ])
    );
}

#[test]
fn chapter_heading_outranks_front_semantics() {
    // 没有 chapter 语义、引文在标题前：标题像正文章节时，语义最多降为提示，不能判掉。
    let page = |n: &str| {
        format!(
            r#"<div epub:type="epigraph"><p>Whither shall I go?</p></div><h2>{n}</h2>{}"#,
            long("The river ran on. ")
        )
    };
    let b = EpubBuilder::new("The Quiet River")
        .file("c1.xhtml", &page("Chapter 1"))
        .file("c2.xhtml", &page("Chapter 2"))
        .nav(vec![
            leaf("Chapter 1", "c1.xhtml"),
            leaf("Chapter 2", "c2.xhtml"),
        ]);
    let book = open(&b);
    assert_eq!(
        kinds(&book),
        titled(&[("Chapter 1", Body), ("Chapter 2", Body)])
    );
    assert!(book.preview.chapters().all(|c| c.narrate));
}
