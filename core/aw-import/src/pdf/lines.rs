// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 去掉页眉、页脚和页码。
//!
//! 只看每页前两行、后两行（“边缘区”）。页码行直接删；数字归一后在足够多页的边缘区重复出现的行
//! 是页眉页脚，也删——例外：像章标题（或等于某个书签标题）的行，在它第一次出现的那一页保留
//! （开篇页上的真标题，后面各页的同名页眉照删）。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::headings::heading;

/// 每页边缘区：前几行、后几行。
const EDGE_LINES: usize = 2;
/// 页眉页脚至少出现在这么多页。
const MIN_REPEAT_PAGES: usize = 3;
/// 或者全书页数的这个比例（百分比），取两者大的。
const REPEAT_PERCENT: usize = 2;
/// 页眉页脚不会比这更长。
const MAX_RUNNING_CHARS: usize = 60;

static PAGE_NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[-–—\s]*(?:\d{1,4}|[ivxlcdm]{1,7})[-–—\s]*|第\s*\d{1,4}\s*页|(?i:page|p\.)\s*\d{1,4}(?:\s*(?i:of|/)\s*\d{1,4})?|\d{1,4}\s*/\s*\d{1,4})$",
    )
    .ok()
});

pub(crate) fn is_page_number(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && PAGE_NUMBER.as_ref().is_some_and(|re| re.is_match(t))
}

/// 归一：去首尾空白、小写、数字变 `#`、连续空白变一个空格。
fn key(line: &str) -> String {
    let lowered: String = line
        .trim()
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect();
    lowered.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 只留字母数字（含汉字），小写。用来比较标题。
pub(crate) fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 每页的行（去掉行尾空白，保留行首缩进），删掉页眉页脚和页码。
pub(crate) fn clean_pages(pages: &[String], titles: &[String]) -> Vec<Vec<String>> {
    let raw: Vec<Vec<String>> = pages
        .iter()
        .map(|p| p.lines().map(|l| l.trim_end().to_string()).collect())
        .collect();
    let repeated = repeated_edge_keys(&raw);
    let titles: HashSet<String> = titles.iter().map(|t| squash(t)).collect();
    let mut seen_heading: HashSet<String> = HashSet::new();
    raw.into_iter()
        .map(|lines| {
            let edges = edge_indices(&lines);
            lines
                .into_iter()
                .enumerate()
                .filter(|(i, line)| {
                    if !edges.contains(i) {
                        return true;
                    }
                    if is_page_number(line) {
                        return false;
                    }
                    if !repeated.contains(&key(line)) {
                        return true;
                    }
                    let headingish = heading(line).is_some() || titles.contains(&squash(line));
                    headingish && seen_heading.insert(line.trim().to_string())
                })
                .map(|(_, l)| l)
                .collect()
        })
        .collect()
}

/// 一页边缘区的行号（只算非空行）。
fn edge_indices(lines: &[String]) -> HashSet<usize> {
    let non_empty: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    let head = non_empty.iter().take(EDGE_LINES);
    let tail = non_empty.iter().rev().take(EDGE_LINES);
    head.chain(tail).copied().collect()
}

/// 在足够多页的边缘区重复出现的归一化行。
fn repeated_edge_keys(pages: &[Vec<String>]) -> HashSet<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for lines in pages {
        let keys: HashSet<String> = edge_indices(lines)
            .into_iter()
            .map(|i| key(&lines[i]))
            .filter(|k| !k.is_empty() && k.chars().count() <= MAX_RUNNING_CHARS)
            .collect();
        for k in keys {
            *counts.entry(k).or_default() += 1;
        }
    }
    let threshold = MIN_REPEAT_PAGES.max((pages.len() * REPEAT_PERCENT).div_ceil(100));
    counts
        .into_iter()
        .filter(|(_, n)| *n >= threshold)
        .map(|(k, _)| k)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_numbers() {
        for yes in [
            "12",
            "- 12 -",
            "第 3 页",
            "Page 7",
            "p. 7",
            "12 / 300",
            "xiv",
            " 5 ",
        ] {
            assert!(is_page_number(yes), "{yes}");
        }
        for no in ["I", "Chapter 1", "第一章", "2026年", "12 个人"] {
            assert!(!is_page_number(no), "{no}");
        }
    }

    #[test]
    fn running_heads_removed_but_opening_title_kept() {
        let pages: Vec<String> = [
            "第一章 风起\n正文一。\n1",
            "第一章 风起\n正文二。\n2",
            "第一章 风起\n正文三。\n3",
            "书名 4\n正文四。",
            "书名 5\n正文五。",
            "书名 6\n正文六。",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let out = clean_pages(&pages, &[]);
        assert_eq!(out[0], ["第一章 风起", "正文一。"]);
        assert_eq!(out[1], ["正文二。"]);
        assert_eq!(out[3], ["正文四。"]);
    }

    #[test]
    fn body_lines_are_not_edges_unless_repeated() {
        let pages = vec!["“是。”\n正文。\n结尾。".to_string(); 2];
        assert_eq!(clean_pages(&pages, &[])[0], ["“是。”", "正文。", "结尾。"]);
    }
}
