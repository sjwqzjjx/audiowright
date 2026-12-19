// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按标题关键词判断前置 / 后置内容，以及时长估算。

use aw_text::Lang;

use crate::ChapterKind;

const FRONT: &[&str] = &[
    "作品信息",
    "内容简介",
    "简介",
    "版权",
    "版权信息",
    "目录",
    "出版说明",
    "copyright",
    "contents",
    "table of contents",
    "title page",
];
const BACK: &[&str] = &[
    "后记",
    "完本感言",
    "作者的话",
    "致谢",
    "附录",
    "afterword",
    "acknowledgments",
    "acknowledgements",
    "about the author",
];

/// 标题完全匹配或以关键词开头时是前置 / 后置内容（英文不分大小写）。
pub fn classify_title(title: &str) -> ChapterKind {
    let t = title.trim().to_lowercase();
    let hit = |list: &[&str]| list.iter().any(|k| t.starts_with(k));
    if hit(FRONT) {
        ChapterKind::Front
    } else if hit(BACK) {
        ChapterKind::Back
    } else {
        ChapterKind::Body
    }
}

/// 标题完全等于某个前置 / 后置关键词（可带冒号）。TXT 里用它把这类单独成行的标题当作章。
pub fn is_exact_keyword(line: &str) -> bool {
    let t = line.trim().trim_end_matches([':', '：']).to_lowercase();
    FRONT.contains(&t.as_str()) || BACK.contains(&t.as_str())
}

/// 中文朗读速度：每秒字数。
pub const ZH_CHARS_PER_SEC: f64 = 4.2;
/// 英文朗读速度：每秒词数。
pub const EN_WORDS_PER_SEC: f64 = 2.6;

/// 字数：不含空白的字符数。
pub fn char_count(text: &str) -> u64 {
    text.chars().filter(|c| !c.is_whitespace()).count() as u64
}

/// 预计朗读时长（毫秒）：中文按字数，英文按词数。
pub fn est_duration_ms(text: &str, lang: Lang) -> u64 {
    let secs = match lang {
        Lang::Zh => char_count(text) as f64 / ZH_CHARS_PER_SEC,
        Lang::En => text.split_whitespace().count() as f64 / EN_WORDS_PER_SEC,
    };
    (secs * 1000.0).round() as u64
}
