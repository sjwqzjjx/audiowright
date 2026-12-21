// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Markdown 导入（pulldown-cmark）。

use std::path::{Path, PathBuf};

use aw_import::{ChapterKind, ImportedBook, NodeKind, SourceFormat, open_source};

use ChapterKind::{Back, Body, Front};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/md")
        .join(name)
}

fn open_text(name: &str, text: &str) -> ImportedBook {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = dir.path().join(name);
    std::fs::write(&p, text).expect("写文件");
    open_source(&p).expect("导入")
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
fn zh_sample() {
    let book = open_source(&fixture("zh.md")).expect("导入");
    let p = &book.preview;
    assert_eq!(p.format, SourceFormat::Markdown);
    assert_eq!(p.title, "山海旧事");
    assert_eq!(p.author.as_deref(), Some("林知远"));
    assert!(!p.has_volumes, "唯一的 # 是书名，不建卷");
    assert_eq!(
        kinds(&book),
        titled(&[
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
            "风从山那边吹过来，小镇醒了。这一行是软换行，应该接上。",
            "人物 身份",
            "阿青 渔夫",
            "一",
            "小节标题作为普通段落保留。",
        ]
    );
    assert_eq!(
        paras_of(&book, "第二章 云涌"),
        ["云压得很低。", "块级 HTML 里的文字照读。"]
    );
    let all = book.paragraphs.join("\n");
    for gone in [
        "注释",
        "代码块",
        "HTML 块",
        "example.com",
        "cover.jpg",
        "tags",
    ] {
        assert!(!all.contains(gone), "不应出现 {gone}");
    }
}

#[test]
fn en_sample() {
    let book = open_source(&fixture("en.md")).expect("导入");
    assert_eq!(
        book.preview.title, "en",
        "没有 front matter、多个 # 时书名用文件名"
    );
    assert_eq!(book.preview.language.as_code(), "en");
    assert_eq!(
        kinds(&book),
        titled(&[
            ("Copyright", Front),
            ("Contents", Front),
            ("Chapter 1: The Bank", Body),
            ("Chapter 2: The Ford", Body),
            ("Acknowledgments", Back),
        ])
    );
    assert_eq!(
        paras_of(&book, "Chapter 1: The Bank"),
        ["The water was slow, and the reeds leaned toward it."]
    );
    assert_eq!(
        paras_of(&book, "Chapter 2: The Ford"),
        ["They crossed at dawn."]
    );
}

#[test]
fn volumes_when_h1_are_volumes() {
    let text = "# 第一卷 少年\n\n## 第一章 出门\n\n走了。\n\n## 第二章 过河\n\n过了。\n\n# 第二卷 江湖\n\n## 第三章 入城\n\n到了。\n";
    let book = open_text("书.md", text);
    assert!(book.preview.has_volumes);
    let vols: Vec<&str> = book
        .preview
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .map(|n| n.title.as_str())
        .collect();
    assert_eq!(vols, ["第一卷 少年", "第二卷 江湖"]);
    assert_eq!(book.preview.chapters().count(), 3);
}

#[test]
fn only_h2_are_chapters_and_text_before_is_front() {
    let text = "写在前面的一段话。\n\n## 风起\n\n风来了。\n\n## 云涌\n\n云来了。\n";
    let book = open_text("无一级.md", text);
    assert_eq!(
        kinds(&book),
        titled(&[("正文前", Front), ("风起", Body), ("云涌", Body)])
    );
}

#[test]
fn single_h1_with_few_h2_is_a_chapter() {
    let text = "# 风起\n\n风来了。\n\n## 小节\n\n还是风。\n";
    let book = open_text("单章.md", text);
    assert_eq!(kinds(&book), titled(&[("风起", Body)]));
    assert_eq!(paras_of(&book, "风起"), ["风来了。", "小节", "还是风。"]);
}

#[test]
fn single_h1_title_when_no_front_matter() {
    let text = "# 山海旧事\n\n## 风起\n\n风来了。\n\n## 云涌\n\n云来了。\n";
    let book = open_text("x.md", text);
    assert_eq!(book.preview.title, "山海旧事");
    assert_eq!(book.preview.chapters().count(), 2);
    // 和 M1 一致：唯一的 # 下有多个 ## 时保留为卷
    assert!(book.preview.has_volumes);
}

#[test]
fn text_inside_block_html_is_kept() {
    let md = "## 第一章 风起\n\n<div class=\"poem\">\n<p>山不在高，有仙则名。</p>\n<p>水不在深，有龙则灵。</p>\n</div>\n\n<!-- 编辑备注：这里不读 -->\n\n<p align=center>风从山那边吹过来。</p>\n\n<script>var x = 1;</script>\n\n## 第二章 云涌\n\n云压得很低。\n";
    let book = open_text("html.md", md);
    assert_eq!(
        paras_of(&book, "第一章 风起"),
        [
            "山不在高，有仙则名。",
            "水不在深，有龙则灵。",
            "风从山那边吹过来。"
        ]
    );
    assert_eq!(paras_of(&book, "第二章 云涌"), ["云压得很低。"]);
}

#[test]
fn autolink_addresses_are_not_read() {
    let md = "## 第一章\n\n详见 <https://example.com/a> 这一页。\n\n## 第二章\n\n乙。\n";
    let book = open_text("auto.md", md);
    assert_eq!(paras_of(&book, "第一章"), ["详见 这一页。"]);
}

#[test]
fn toml_front_matter_gives_title_and_is_not_read() {
    let md = "+++\ntitle = \"山海旧事\"\nauthor = \"林知远\"\n+++\n\n## 第一章\n\n甲。\n\n## 第二章\n\n乙。\n";
    let book = open_text("toml.md", md);
    assert_eq!(book.preview.title, "山海旧事");
    assert_eq!(book.preview.author.as_deref(), Some("林知远"));
    assert!(
        book.paragraphs.iter().all(|p| !p.contains("title")),
        "{:?}",
        book.paragraphs
    );
}
