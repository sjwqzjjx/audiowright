// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 去掉页眉、页脚和页码。
//!
//! 只看每页前两行、后两行（“边缘区”），并且按位置分槽（第 1 行、第 2 行、倒数第 1 行……）：
//! - 页码：某个槽在足够多的页上都是页码时，这个槽上的页码才删（开篇页上只写“1”的章标题保留）。
//! - 页眉页脚：同一个槽上、数字归一后相同的行，出现至少 3 次，并且在它首末出现之间的页里
//!   占比足够高（连续出现，不是零星重复），才删。以句末标点结尾的行是正文，不删。
//!   像章标题（或等于某个书签标题）的行，在它第一次出现的那一页保留。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::headings::heading;

/// 每页边缘区：前几行、后几行。
const EDGE_LINES: usize = 2;
/// 页眉页脚至少出现在这么多页。
const MIN_REPEAT_PAGES: usize = 3;
/// 页眉页脚在首末出现之间的页里至少占这个比例（百分比）。奇偶页交替的页眉约占 50%。
const MIN_COVERAGE_PERCENT: usize = 40;
/// 某个槽上至少这个比例（百分比）的页是页码，才把这个槽当页码位置。
const PAGE_NUMBER_SLOT_PERCENT: usize = 30;
/// 页码位置至少要在这么多页上出现。
const MIN_PAGE_NUMBER_PAGES: usize = 2;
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

/// 以句末标点结尾（可带收尾引号括号）的行是句子，不会是页眉页脚。
fn ends_sentence(line: &str) -> bool {
    line.trim()
        .trim_end_matches(['”', '’', '"', '\'', '）', ')', '」', '』', '】', '》'])
        .ends_with(['。', '！', '？', '…', '；', '.', '!', '?', ';'])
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

/// 边缘区的位置：从上数第 k 个非空行，或从下数第 k 个。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Top(usize),
    Bottom(usize),
}

/// 一页边缘区的（行号，位置）。短页上同一行可能同时占上下两个位置。
fn edge_slots(lines: &[String]) -> Vec<(usize, Slot)> {
    let non_empty: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    let head = non_empty
        .iter()
        .take(EDGE_LINES)
        .enumerate()
        .map(|(k, &i)| (i, Slot::Top(k)));
    let tail = non_empty
        .iter()
        .rev()
        .take(EDGE_LINES)
        .enumerate()
        .map(|(k, &i)| (i, Slot::Bottom(k)));
    head.chain(tail).collect()
}

/// 判定结果：哪些位置是页码位置，哪些（位置，归一化行）是页眉页脚。
struct Running {
    page_number_slots: HashSet<Slot>,
    lines: HashSet<(Slot, String)>,
}

impl Running {
    fn find(pages: &[Vec<String>]) -> Self {
        let mut numbers: HashMap<Slot, usize> = HashMap::new();
        let mut seen: HashMap<(Slot, String), Vec<usize>> = HashMap::new();
        for (p, lines) in pages.iter().enumerate() {
            for (i, slot) in edge_slots(lines) {
                let line = &lines[i];
                if is_page_number(line) {
                    *numbers.entry(slot).or_default() += 1;
                    continue;
                }
                let k = key(line);
                if k.is_empty() || k.chars().count() > MAX_RUNNING_CHARS || ends_sentence(line) {
                    continue;
                }
                seen.entry((slot, k)).or_default().push(p);
            }
        }
        let number_threshold =
            MIN_PAGE_NUMBER_PAGES.max((pages.len() * PAGE_NUMBER_SLOT_PERCENT).div_ceil(100));
        let page_number_slots = numbers
            .into_iter()
            .filter(|(_, n)| *n >= number_threshold)
            .map(|(s, _)| s)
            .collect();
        let lines = seen
            .into_iter()
            .filter(|(_, at)| {
                let span = at.last().unwrap_or(&0) - at.first().unwrap_or(&0) + 1;
                at.len() >= MIN_REPEAT_PAGES && at.len() * 100 >= span * MIN_COVERAGE_PERCENT
            })
            .map(|(k, _)| k)
            .collect();
        Self {
            page_number_slots,
            lines,
        }
    }
}

/// 每页的行（去掉行尾空白，保留行首缩进），删掉页眉页脚和页码。
pub(crate) fn clean_pages(pages: &[String], titles: &[String]) -> Vec<Vec<String>> {
    let raw: Vec<Vec<String>> = pages
        .iter()
        .map(|p| p.lines().map(|l| l.trim_end().to_string()).collect())
        .collect();
    let running = Running::find(&raw);
    let titles: HashSet<String> = titles.iter().map(|t| squash(t)).collect();
    let mut seen_heading: HashSet<String> = HashSet::new();
    raw.into_iter()
        .map(|lines| {
            let mut slots: HashMap<usize, Vec<Slot>> = HashMap::new();
            for (i, slot) in edge_slots(&lines) {
                slots.entry(i).or_default().push(slot);
            }
            lines
                .into_iter()
                .enumerate()
                .filter(|(i, line)| {
                    let Some(slots) = slots.get(i) else {
                        return true;
                    };
                    if is_page_number(line) {
                        return !slots.iter().any(|s| running.page_number_slots.contains(s));
                    }
                    let k = key(line);
                    if !slots
                        .iter()
                        .any(|&s| running.lines.contains(&(s, k.clone())))
                    {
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

    /// 200 页的书：每页页首是书名页眉、页尾是页码；短对白偶尔落在页首或页尾。
    fn novel(extra: impl Fn(usize) -> Option<&'static str>) -> Vec<String> {
        (0..200)
            .map(|i| {
                let body = format!("第{i}页的正文写得比较长，一句接一句。\n还有一行正文。");
                match extra(i) {
                    Some(line) if i % 2 == 0 => format!("山海旧事\n{line}\n{body}\n{i}"),
                    Some(line) => format!("山海旧事\n{body}\n{line}\n{i}"),
                    None => format!("山海旧事\n{body}\n{i}"),
                }
            })
            .collect()
    }

    #[test]
    fn short_dialogue_repeated_at_page_edges_is_kept() {
        for line in ["嗯。", "He nodded", "“好。”"] {
            let pages = novel(|i| (i % 23 == 5).then_some(line));
            let out = clean_pages(&pages, &[]);
            let kept = out.iter().flatten().filter(|l| l.trim() == line).count();
            let expected = (0..200).filter(|i| i % 23 == 5).count();
            assert_eq!(kept, expected, "{line} 被当成页眉页脚删掉了");
            assert!(out.iter().flatten().all(|l| l != "山海旧事"), "页眉应删");
            assert!(out.iter().flatten().all(|l| !is_page_number(l)), "页码应删");
        }
    }

    #[test]
    fn digit_only_chapter_titles_are_kept_when_page_numbers_sit_elsewhere() {
        // 每 20 页一章，开篇页首行只写章号“1”“2”…；页码在页尾。
        let pages: Vec<String> = (0..200)
            .map(|i| {
                let body = format!("第{i}页的正文写得比较长，一句接一句。");
                let n = i + 1;
                if i % 20 == 0 {
                    format!("{}\n{body}\n{n}", i / 20 + 1)
                } else {
                    format!("{body}\n{n}")
                }
            })
            .collect();
        let out = clean_pages(&pages, &[]);
        assert_eq!(out[0][0], "1");
        assert_eq!(out[20][0], "2");
        assert!(
            out.iter().all(|p| p.len() == 1 || p[0].len() <= 2),
            "页尾页码应删"
        );
        assert_eq!(out[1].len(), 1);
    }

    #[test]
    fn body_lines_are_not_edges_unless_repeated() {
        let pages = vec!["“是。”\n正文。\n结尾。".to_string(); 2];
        assert_eq!(clean_pages(&pages, &[])[0], ["“是。”", "正文。", "结尾。"]);
    }
}
