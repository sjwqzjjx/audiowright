// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 公共前置 / 后置页识别在 TXT 上的表现（EPUB / Markdown / MOBI / PDF 各自的测试里另有覆盖）。

use std::path::{Path, PathBuf};

use aw_import::{ChapterKind, ImportedBook, classify_title, open_source};

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).expect("写文件");
    p
}

fn kinds(book: &ImportedBook) -> Vec<(String, ChapterKind, bool, bool)> {
    book.preview
        .chapters()
        .map(|c| (c.title.clone(), c.chapter_kind, c.narrate, c.maybe_front))
        .collect()
}

#[test]
fn txt_front_body_back() {
    let dir = tempfile::tempdir().expect("临时目录");
    let body = "正文。".repeat(200);
    let text = format!(
        "山海旧事\n林知远 著\n\nISBN 978-7-0000-0000-0\n版权所有 侵权必究\n\n献词\n\n献给母亲。\n\n第一章 风起\n\n{body}\n\n第二章 云涌\n\n{body}\n\n作者简介\n\n林知远，写书的人。\n\n后记\n\n写完了。\n"
    );
    let book = open_source(&write(dir.path(), "山海旧事.txt", &text)).expect("导入");
    let k = kinds(&book);
    use ChapterKind::{Back, Body, Front};
    assert_eq!(
        k.iter().map(|x| (x.0.as_str(), x.1)).collect::<Vec<_>>(),
        [
            ("正文前", Front),
            ("献词", Front),
            ("第一章 风起", Body),
            ("第二章 云涌", Body),
            ("作者简介", Back),
            ("后记", Back),
        ]
    );
    for (title, kind, narrate, _) in &k {
        assert_eq!(*narrate, *kind == Body, "{title}");
    }
}

#[test]
fn english_keywords_need_word_boundary() {
    assert_eq!(classify_title("Contentment"), ChapterKind::Body);
    assert_eq!(classify_title("Covered Wagons"), ChapterKind::Body);
    assert_eq!(classify_title("Copyright Page"), ChapterKind::Front);
    assert_eq!(classify_title("Praise for The Road"), ChapterKind::Front);
    assert_eq!(classify_title("About the Author"), ChapterKind::Back);
}

#[test]
fn body_chapters_have_no_hint() {
    let dir = tempfile::tempdir().expect("临时目录");
    let text = "第一章 出版社\n\n他走进出版社，看见定价牌。\n\n第二章 夜\n\n夜里很安静。\n";
    let book = open_source(&write(dir.path(), "a.txt", text)).expect("导入");
    assert!(
        kinds(&book)
            .iter()
            .all(|k| k.1 == ChapterKind::Body && !k.3)
    );
}
