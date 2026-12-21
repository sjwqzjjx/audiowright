// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! EPUB 结构语义：`epub:type`、EPUB 2 guide 的 type、EPUB 3 landmarks → 前置 / 后置 / 正文。

use crate::ChapterKind;

const FRONT: &[&str] = &[
    "cover",
    "titlepage",
    "title-page",
    "halftitlepage",
    "halftitle",
    "copyright-page",
    "copyright",
    "toc",
    "dedication",
    "epigraph",
    "frontmatter",
    "imprint",
    "imprimatur",
    "loi",
    "lot",
    "seriespage",
    "other-credits",
];
const BACK: &[&str] = &[
    "backmatter",
    "appendix",
    "colophon",
    "index",
    "glossary",
    "bibliography",
    "endnotes",
    "rearnotes",
    "afterword",
    "acknowledgments",
    "acknowledgements",
];
const BODY: &[&str] = &[
    "bodymatter",
    "chapter",
    "part",
    "volume",
    "text",
    "prologue",
];

/// 可以出现在正文章节内部的类型：在正文语义之后出现时不代表整页是前置页。
const IN_CHAPTER: &[&str] = &["epigraph"];

fn words(types: &str) -> Vec<String> {
    types
        .split_whitespace()
        .map(|w| w.rsplit(':').next().unwrap_or(w).to_ascii_lowercase())
        .collect()
}

/// 这个 type 值只由“章内也会出现”的类型组成（如 epigraph）。
pub(crate) fn is_in_chapter(types: &str) -> bool {
    let words = words(types);
    !words.is_empty() && words.iter().all(|w| IN_CHAPTER.contains(&w.as_str()))
}

/// 一个 type 值（可含多个空格分开的词）→ 结构语义。前置 / 后置词优先于正文词。
pub(crate) fn kind_of(types: &str) -> Option<ChapterKind> {
    let words = words(types);
    let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    if any(FRONT) {
        Some(ChapterKind::Front)
    } else if any(BACK) {
        Some(ChapterKind::Back)
    } else if any(BODY) {
        Some(ChapterKind::Body)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(kind_of("bodymatter chapter"), Some(ChapterKind::Body));
        assert_eq!(kind_of("frontmatter toc"), Some(ChapterKind::Front));
        assert_eq!(kind_of("Copyright-Page"), Some(ChapterKind::Front));
        assert_eq!(kind_of("z3998:colophon"), Some(ChapterKind::Back));
        assert_eq!(kind_of("noteref"), None);
    }
}
