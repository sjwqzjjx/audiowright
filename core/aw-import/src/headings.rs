// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! TXT / Markdown 的卷章标题识别。

use std::sync::LazyLock;

use regex::Regex;

use crate::classify::exact_keyword;

/// 标题行（去掉首尾空白后）最多这么多个字。
pub const MAX_HEADING_CHARS: usize = 40;

const NUM: &str = "[一二三四五六七八九十百千万零〇两0-9０-９]+";

fn compile(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static VOLUME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    compile(&format!(
        r"^(第{NUM}[卷部册集]|卷{NUM}|(?i:(book|part|volume)\s+([0-9]+|[ivxlc]+)\b))"
    ))
});
static CHAPTER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    compile(&format!(
        r"^(第{NUM}[章回节]|(?i:chapter\s+([0-9]+|[ivxlc]+)\b)|序章|楔子|尾声|番外)"
    ))
});

/// 英文书常见的正文开篇标题（不参与 TXT 的标题识别，只用于前置页判断的“正文保护”）。
static PROLOGUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r"^(?i:(prologue|epilogue|chapter\s+\w+)\b)"));

/// 标题像卷（第X卷、Part N、Book N）。
pub(crate) fn is_volume_heading(title: &str) -> bool {
    VOLUME.as_ref().is_some_and(|r| r.is_match(title.trim()))
}

/// 标题像正文章节或卷（第X章、Chapter N、序章、楔子、Part N、Prologue）。
pub(crate) fn is_body_heading(title: &str) -> bool {
    let t = title.trim();
    let is = |re: &LazyLock<Option<Regex>>| re.as_ref().is_some_and(|r| r.is_match(t));
    is(&CHAPTER) || is(&VOLUME) || is(&PROLOGUE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Volume,
    Chapter,
    /// 单独成行的前置 / 后置关键词（内容简介、后记），按章处理，但不算“识别出章这一级”。
    Keyword,
}

/// 判断一行是不是标题；是的话返回层级和标题文字（Markdown 去掉 `#`，连续空白合成一个空格）。
pub fn heading(line: &str) -> Option<(Level, String)> {
    raw_heading(line).map(|(level, title)| {
        (
            level,
            title.split_whitespace().collect::<Vec<_>>().join(" "),
        )
    })
}

fn raw_heading(line: &str) -> Option<(Level, String)> {
    let t = line.trim().trim_start_matches('\u{3000}').trim();
    if t.is_empty() || t.chars().count() > MAX_HEADING_CHARS || ends_like_sentence(t) {
        return None;
    }
    if let Some(rest) = t.strip_prefix("## ") {
        return Some((Level::Chapter, rest.trim().to_string()));
    }
    if let Some(rest) = t.strip_prefix("# ") {
        return Some((Level::Volume, rest.trim().to_string()));
    }
    let is = |re: &LazyLock<Option<Regex>>| re.as_ref().is_some_and(|r| r.is_match(t));
    if is(&VOLUME) {
        Some((Level::Volume, t.to_string()))
    } else if is(&CHAPTER) {
        Some((Level::Chapter, t.to_string()))
    } else if let Some(k) = exact_keyword(t) {
        // 中文关键词去掉中间空白（“目　录” → “目录”）；英文保留原写法
        let title = if k.is_ascii() {
            t.trim_end_matches([':', '：'])
        } else {
            k
        };
        Some((Level::Keyword, title.to_string()))
    } else {
        None
    }
}

/// 以句末标点结尾的行是正文，不是标题（“第一章写完了。”）。
fn ends_like_sentence(t: &str) -> bool {
    t.ends_with(['。', '！', '？', '…', '”', '」', '；', '，'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(heading("第一卷 少年").map(|h| h.0), Some(Level::Volume));
        assert_eq!(heading("卷三").map(|h| h.0), Some(Level::Volume));
        assert_eq!(heading("Part IV").map(|h| h.0), Some(Level::Volume));
        assert_eq!(
            heading("第十二回 大闹天宫").map(|h| h.0),
            Some(Level::Chapter)
        );
        assert_eq!(heading("　　第3章").map(|h| h.0), Some(Level::Chapter));
        assert_eq!(heading("Chapter 12").map(|h| h.0), Some(Level::Chapter));
        assert_eq!(heading("楔子").map(|h| h.0), Some(Level::Chapter));
        assert_eq!(heading("后记：").map(|h| h.0), Some(Level::Keyword));
        assert_eq!(heading("他说第一章写得好"), None);
        assert_eq!(heading("Chapterhouse"), None);
        assert_eq!(heading("第一章写完了。"), None);
        assert_eq!(
            heading("第一回     靈根\u{3000}心性").map(|h| h.1),
            Some("第一回 靈根 心性".into())
        );
    }
}
