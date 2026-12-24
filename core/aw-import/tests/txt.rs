// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! TXT / Markdown 导入预览。

use std::path::{Path, PathBuf};

use aw_import::{ChapterKind, ImportedBook, NodeKind, SourceFormat, open_source};
use aw_text::Lang;

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("写测试文件");
    path
}

fn open_txt(name: &str, bytes: &[u8]) -> ImportedBook {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = write(dir.path(), name, bytes);
    open_source(&path).expect("导入")
}

fn titles(book: &ImportedBook, kind: NodeKind) -> Vec<String> {
    book.preview
        .nodes
        .iter()
        .filter(|n| n.kind == kind)
        .map(|n| n.title.clone())
        .collect()
}

fn para(n: usize) -> String {
    format!("　　这是第{n}段正文，内容用来测试导入。他说：“好的。”\n")
}

fn two_level_text() -> String {
    let mut s = String::new();
    for v in ["第一卷 少年", "第二卷 青年"] {
        s.push_str(&format!("{v}\n"));
        for c in ["第一章 开始", "第二章 继续"] {
            s.push_str(&format!("{c}\n"));
            for i in 0..3 {
                s.push_str(&para(i));
            }
        }
    }
    s
}

#[test]
fn utf8_volumes_and_chapters() {
    let book = open_txt("书.txt", two_level_text().as_bytes());
    let p = &book.preview;
    assert_eq!(p.format, SourceFormat::Txt);
    assert_eq!(p.title, "书");
    assert_eq!(p.language, Lang::Zh);
    assert!(p.has_volumes);
    assert_eq!(
        titles(&book, NodeKind::Volume),
        vec!["第一卷 少年", "第二卷 青年"]
    );
    assert_eq!(titles(&book, NodeKind::Chapter).len(), 4);
    let vol = &p.nodes[0];
    let chapters: Vec<_> = p
        .nodes
        .iter()
        .filter(|n| n.parent == Some(vol.id))
        .collect();
    assert_eq!(chapters.len(), 2);
    let ch = chapters[0];
    assert_eq!(ch.paragraphs.len(), 3);
    assert!(book.paragraphs[ch.paragraphs.start as usize].starts_with("这是第0段"));
    assert_eq!(
        vol.char_count,
        chapters.iter().map(|c| c.char_count).sum::<u32>()
    );
    assert!(ch.est_duration_ms > 0);
}

#[test]
fn only_chapters_flat() {
    let text = "第1章 甲\n内容一。\n第2章 乙\n内容二。\n";
    let book = open_txt("b.txt", text.as_bytes());
    assert!(!book.preview.has_volumes);
    assert_eq!(
        titles(&book, NodeKind::Chapter),
        vec!["第1章 甲", "第2章 乙"]
    );
    assert!(book.preview.nodes.iter().all(|n| n.parent.is_none()));
}

#[test]
fn only_volume_level_becomes_chapters() {
    let text = "第一卷\n内容一。\n第二卷\n内容二。\n";
    let book = open_txt("b.txt", text.as_bytes());
    assert!(!book.preview.has_volumes);
    assert_eq!(titles(&book, NodeKind::Chapter), vec!["第一卷", "第二卷"]);
}

#[test]
fn gbk_detected() {
    let text = two_level_text();
    let (bytes, _, _) = encoding_rs::GBK.encode(&text);
    let book = open_txt("gbk.txt", &bytes);
    assert_eq!(titles(&book, NodeKind::Volume)[0], "第一卷 少年");
    assert!(
        book.preview.warnings.is_empty(),
        "{:?}",
        book.preview.warnings
    );
}

#[test]
fn utf16_bom() {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in two_level_text().encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let book = open_txt("u16.txt", &bytes);
    assert_eq!(titles(&book, NodeKind::Chapter).len(), 4);
}

#[test]
fn utf8_bom_stripped() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice("第1章 甲\n内容。\n".as_bytes());
    let book = open_txt("b.txt", &bytes);
    assert_eq!(titles(&book, NodeKind::Chapter), vec!["第1章 甲"]);
}

#[test]
fn no_headings_chunks_10k() {
    let line = "这是一段没有标题的正文内容，用来测试按长度切分的效果。".repeat(10);
    let text: String = (0..120).map(|_| format!("{line}\n")).collect();
    let book = open_txt("plain.txt", text.as_bytes());
    let chapters = titles(&book, NodeKind::Chapter);
    let total: u32 = book.preview.nodes.iter().map(|n| n.char_count).sum();
    assert!(total > 30_000);
    assert_eq!(chapters.len(), (total as usize).div_ceil(10_000));
    assert_eq!(chapters[0], "第 1 部分");
    assert_eq!(book.preview.warnings.len(), 1);
}

#[test]
fn markdown_headings() {
    let text = "# Part One\n\n## Chapter 1\n\nIt was a dark night.\nThe rain fell.\n\n## Chapter 2\n\nMorning came.\n";
    let book = open_txt("story.md", text.as_bytes());
    assert_eq!(book.preview.format, SourceFormat::Markdown);
    assert_eq!(book.preview.language, Lang::En);
    assert_eq!(titles(&book, NodeKind::Volume), vec!["Part One"]);
    assert_eq!(
        titles(&book, NodeKind::Chapter),
        vec!["Chapter 1", "Chapter 2"]
    );
    let ch = book
        .preview
        .nodes
        .iter()
        .find(|n| n.title == "Chapter 1")
        .expect("章");
    // 英文硬换行并成一段
    assert_eq!(ch.paragraphs.len(), 1);
    assert_eq!(
        book.paragraphs[ch.paragraphs.start as usize],
        "It was a dark night. The rain fell."
    );
}

#[test]
fn english_chapters() {
    let text = "CHAPTER I\n\nCall me Ishmael. Some years ago.\n\nChapter II\n\nIt was cold.\n";
    let book = open_txt("moby.txt", text.as_bytes());
    assert_eq!(
        titles(&book, NodeKind::Chapter),
        vec!["CHAPTER I", "Chapter II"]
    );
}

#[test]
fn front_back_classified() {
    let text = "内容简介\n这是一本书。\n第一章 开始\n正文。\n后记\n写完了。\n";
    let book = open_txt("b.txt", text.as_bytes());
    let nodes = &book.preview.nodes;
    assert_eq!(nodes.len(), 3);
    assert_eq!(
        (nodes[0].chapter_kind, nodes[0].narrate),
        (ChapterKind::Front, false)
    );
    assert_eq!(
        (nodes[1].chapter_kind, nodes[1].narrate),
        (ChapterKind::Body, true)
    );
    assert_eq!(
        (nodes[2].chapter_kind, nodes[2].narrate),
        (ChapterKind::Back, false)
    );
}

#[test]
fn text_before_first_heading_is_front() {
    let text = "某某著\n本书由某某出版。\n第一章 开始\n正文。\n";
    let book = open_txt("b.txt", text.as_bytes());
    let first = &book.preview.nodes[0];
    assert_eq!(first.chapter_kind, ChapterKind::Front);
    assert!(!first.narrate);
}

#[test]
fn toc_lines_without_body_are_dropped() {
    let text = "第一章 甲\n第二章 乙\n第一章 甲\n正文甲。\n第二章 乙\n正文乙。\n";
    let book = open_txt("b.txt", text.as_bytes());
    assert_eq!(
        titles(&book, NodeKind::Chapter),
        vec!["第一章 甲", "第二章 乙"]
    );
    assert_eq!(book.preview.warnings.len(), 2);
}

#[test]
fn long_line_is_not_heading() {
    let long = format!("第一章{}", "很".repeat(60));
    let text = format!("第1章 甲\n{long}\n");
    let book = open_txt("b.txt", text.as_bytes());
    assert_eq!(titles(&book, NodeKind::Chapter), vec!["第1章 甲"]);
}

#[test]
fn empty_txt_is_rejected() {
    for bytes in [&b""[..], b"   \n\n  \n"] {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("empty.txt");
        std::fs::write(&path, bytes).expect("写文件");
        match aw_import::open_source(&path) {
            Err(aw_import::ImportError::Corrupt(msg)) => assert!(msg.contains("正文"), "{msg}"),
            other => panic!("空文件应报错：{:?}", other.map(|b| b.preview.nodes.len())),
        }
    }
}

#[test]
fn deterministic_twice() {
    let a = open_txt("b.txt", two_level_text().as_bytes());
    let b = open_txt("b.txt", two_level_text().as_bytes());
    assert_eq!(a.preview.nodes, b.preview.nodes);
    assert_eq!(a.paragraphs, b.paragraphs);
}

#[test]
fn lossy_encoding_warns() {
    let mut bytes = "第一章 开始\n正文正文正文。\n".repeat(200).into_bytes();
    bytes.extend_from_slice(&[0xFF, 0xFE, 0xFD, 0x80, 0x81]);
    // UTF-8 里混进非法字节：解码后有替换字符
    let dir = tempfile::tempdir().expect("临时目录");
    let path = write(dir.path(), "bad.txt", &bytes);
    let book = open_source(&path).expect("导入");
    assert!(
        book.preview
            .warnings
            .iter()
            .any(|w| w.message.contains("编码"))
    );
}

#[test]
fn unsupported_and_missing() {
    let dir = tempfile::tempdir().expect("临时目录");
    let pdf = write(dir.path(), "a.pdf", b"%PDF");
    assert!(matches!(
        open_source(&pdf),
        Err(aw_import::ImportError::UnsupportedFormat)
    ));
    let missing = dir.path().join("none.txt");
    assert!(matches!(
        open_source(&missing),
        Err(aw_import::ImportError::Io(_))
    ));
}

#[test]
fn hard_wrapped_chinese_joined() {
    // 空行分段、段内硬换行（古腾堡式排版）：续行拼回同一段
    let text = "第一回 开始\n\n蓋聞天地之數，有十二萬九千六百歲為一元。將一元分為十二會，乃子、丑、寅\n、卯、辰、巳之十二支也。\n\n　　詩曰：\n　　　　混沌未分天地亂。\n\n第二段開頭\n接着寫。\n";
    let book = open_txt("wrap.txt", text.as_bytes());
    let ch = book.preview.chapters().next().expect("章");
    let paras = book.chapter_paragraphs(ch);
    assert_eq!(
        paras,
        [
            "蓋聞天地之數，有十二萬九千六百歲為一元。將一元分為十二會，乃子、丑、寅、卯、辰、巳之十二支也。",
            "詩曰：",
            "混沌未分天地亂。",
            "第二段開頭接着寫。",
        ]
    );
}

#[test]
fn one_line_per_paragraph_without_markers() {
    // 没有空行也没有缩进：每行就是一段，不能把整章拼成一段
    let text = "第一章 开始\n第一段。\n第二段。\n第三段\n";
    let book = open_txt("lines.txt", text.as_bytes());
    let ch = book.preview.chapters().next().expect("章");
    assert_eq!(book.chapter_paragraphs(ch).len(), 3);
}

/// 每章一段正文，标题照给定的写。
fn book_with(headings: &[&str]) -> ImportedBook {
    let text: String = headings
        .iter()
        .enumerate()
        .map(|(i, h)| format!("{h}\n\n{}\n", para(i)))
        .collect();
    open_txt("书.txt", text.as_bytes())
}

fn gap_warning(book: &ImportedBook) -> Option<&str> {
    let mut found = book.preview.warnings.iter().map(|w| w.message.as_str());
    found.find(|m| m.contains("编号不连续"))
}

#[test]
fn headings_may_end_with_exclamation_or_question_marks() {
    let all = [
        "第21章、家庭地位",
        "第22章、枪！",
        "第23章、罗老板",
        "第24章 是谁？",
        "第25章动手！",
        "第26章 熄。",
        "第27章、结束",
    ];
    let book = book_with(&all);
    assert_eq!(titles(&book, NodeKind::Chapter), all);
    assert_eq!(gap_warning(&book), None);
}

#[test]
fn sentences_that_mention_a_chapter_stay_in_the_text() {
    let text = format!(
        "第一章 开始\n\n{}　　第五章写完了！\n　　第一章写完了！\n\n第二章 继续\n\n{}",
        para(1),
        para(2)
    );
    let book = open_txt("书.txt", text.as_bytes());
    assert_eq!(
        titles(&book, NodeKind::Chapter),
        ["第一章 开始", "第二章 继续"]
    );
}

#[test]
fn gaps_in_chapter_numbers_are_reported() {
    let book = book_with(&["第九章 甲", "第十章 乙", "第十二章 丙", "第十五章 丁"]);
    let message = gap_warning(&book).expect("应提示断档");
    assert!(message.contains("2 处"), "{message}");
    assert!(
        message.contains("第十章 乙") && message.contains("第十二章 丙"),
        "{message}"
    );
    // 每卷重新编号、章下分节都不算断档。
    let book = book_with(&[
        "第一卷 上",
        "第1章 甲",
        "第2章 乙",
        "第二卷 下",
        "第1章 丙",
        "第一节 丁",
        "第2章 戊",
    ]);
    assert_eq!(gap_warning(&book), None);
}
