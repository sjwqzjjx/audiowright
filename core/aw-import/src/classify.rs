// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按标题关键词判断前置 / 后置内容，以及时长估算。

use aw_text::Lang;

use crate::ChapterKind;

/// 前置内容的标题关键词（英文小写）。设计 §10.2。
const FRONT: &[&str] = &[
    "封面",
    "扉页",
    "书名页",
    "献词",
    "题词",
    "版权",
    "版权信息",
    "版权页",
    "出版说明",
    "出版信息",
    "目录",
    "图书在版编目",
    "作品信息",
    "内容简介",
    "内容提要",
    "简介",
    "推荐语",
    "名家推荐",
    "赞誉",
    "作者简介",
    "关于作者",
    "cover",
    "title page",
    "half title",
    "half-title",
    "dedication",
    "epigraph",
    "copyright",
    "contents",
    "table of contents",
    "praise for",
    "also by",
    "imprint",
    "frontispiece",
];
/// 后置内容的标题关键词（英文小写）。
const BACK: &[&str] = &[
    "后记",
    "完本感言",
    "作者的话",
    "致谢",
    "附录",
    "参考文献",
    "译后记",
    "出版后记",
    "索引",
    "afterword",
    "acknowledgments",
    "acknowledgements",
    "about the author",
    "appendix",
    "bibliography",
    "colophon",
    "glossary",
];

/// 标题是否以关键词开头。英文关键词后面不能紧跟字母或数字（`contents` 不匹配 `Contentment`）；
/// 中文关键词比较时忽略空白（“目　录”“版 权 页”）。
fn starts_with_keyword(title: &str, keyword: &str) -> bool {
    if !keyword.is_ascii() {
        return squash_ws(title).starts_with(keyword);
    }
    let Some(rest) = title.strip_prefix(keyword) else {
        return false;
    };
    !rest.starts_with(|c: char| c.is_ascii_alphanumeric())
}

fn squash_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 标题命中哪张关键词表（不看位置）。
pub(crate) fn keyword_kind(title: &str) -> Option<ChapterKind> {
    let t = title.trim().to_lowercase();
    let hit = |list: &[&str]| list.iter().any(|k| starts_with_keyword(&t, k));
    if hit(FRONT) {
        Some(ChapterKind::Front)
    } else if hit(BACK) {
        Some(ChapterKind::Back)
    } else {
        None
    }
}

/// 正文开始之后的关键词判断：后置关键词照旧按开头匹配（“后记：写在最后”“Appendix A”）；
/// 前置关键词只有整个标题就是它（可带冒号）时才算——正文中段的“Cover Story”“简介之外”是正文。
pub(crate) fn keyword_kind_in_body(title: &str) -> Option<ChapterKind> {
    match keyword_kind(title) {
        Some(ChapterKind::Front) => {
            let exact = exact_keyword(title).is_some_and(|k| FRONT.contains(&k));
            exact.then_some(ChapterKind::Front)
        }
        other => other,
    }
}

/// 只看标题判断前置 / 后置（预览编辑时用；导入时由 `matter` 结合位置和内容再判一次）。
pub fn classify_title(title: &str) -> ChapterKind {
    keyword_kind(title).unwrap_or(ChapterKind::Body)
}

/// 整行等于某个前置 / 后置关键词（可带冒号）时返回关键词的标准写法（中文去掉中间的空白）。
/// TXT 里用它把这类单独成行的标题当作章。
pub(crate) fn exact_keyword(line: &str) -> Option<&'static str> {
    let t = line.trim().trim_end_matches([':', '：']).to_lowercase();
    let squashed = squash_ws(&t);
    FRONT
        .iter()
        .chain(BACK)
        .find(|k| **k == t || (!k.is_ascii() && **k == squashed))
        .copied()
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
