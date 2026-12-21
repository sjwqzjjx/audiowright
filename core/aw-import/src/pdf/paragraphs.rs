// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 行 → 段落。PDF 的文字是一行一行的，段落边界要猜：
//! 空行、下一行缩进、上一行或下一行像标题、上一行以句末标点结束且明显短于典型行长、
//! 上一行特别短 → 断段；否则合并（中文直接相连，英文加空格；`字母-` 换行接小写字母时去掉连字符）。
//! 跨页也一样处理，所以跨页断开的段落会接回去。

use crate::epub::xhtml::Block;
use crate::headings::heading;

/// 以句末标点结束、且短于典型行长的这个比例（百分比）→ 段落结束。
const SHORT_WITH_STOP_PERCENT: usize = 80;
/// 短于典型行长的这个比例 → 不管标点，段落结束（标题、诗行、对话短句）。
const VERY_SHORT_PERCENT: usize = 50;
/// 没有足够的行算典型行长时用这个。
const DEFAULT_TYPICAL: usize = 40;
/// 典型行长取第 90 百分位。
const TYPICAL_PERCENTILE: usize = 90;

const STOPS: &[char] = &[
    '。', '！', '？', '…', '”', '」', '』', '）', '.', '!', '?', ':', '：', '"', '\'', ')', '；',
    ';', '’',
];

/// 典型行长（字符数，不含行首缩进）。
pub(crate) fn typical_len<'a>(lines: impl Iterator<Item = &'a String>) -> usize {
    let mut lens: Vec<usize> = lines
        .map(|l| l.trim().chars().count())
        .filter(|&n| n >= 4)
        .collect();
    if lens.is_empty() {
        return DEFAULT_TYPICAL;
    }
    lens.sort_unstable();
    lens[(lens.len() - 1) * TYPICAL_PERCENTILE / 100]
}

/// 逐行接收，产出段落块（以及调用方插进来的锚点块）。
pub(crate) struct Paragraphs {
    typical: usize,
    current: String,
    last_line: String,
    pub out: Vec<Block>,
}

impl Paragraphs {
    pub fn new(typical: usize) -> Self {
        Self {
            typical: typical.max(1),
            current: String::new(),
            last_line: String::new(),
            out: Vec::new(),
        }
    }

    pub fn flush(&mut self) {
        let p = self.current.trim().to_string();
        self.current.clear();
        self.last_line.clear();
        if !p.is_empty() {
            self.out.push(Block::Para(p));
        }
    }

    /// 在当前位置切开并插入一个块（锚点）。
    pub fn insert(&mut self, block: Block) {
        self.flush();
        self.out.push(block);
    }

    pub fn line(&mut self, raw: &str) {
        let text = raw.trim();
        if text.is_empty() {
            self.flush();
            return;
        }
        let indented =
            raw.starts_with('\u{3000}') || raw.starts_with("  ") || raw.starts_with('\t');
        if !self.current.is_empty() && self.breaks_before(text, indented) {
            self.flush();
        }
        if self.current.is_empty() {
            self.current.push_str(text);
        } else {
            join(&mut self.current, text);
        }
        self.last_line = text.to_string();
    }

    fn breaks_before(&self, next: &str, indented: bool) -> bool {
        let prev = self.last_line.as_str();
        let len = prev.chars().count() * 100;
        indented
            || heading(next).is_some()
            || heading(prev).is_some()
            || (prev.ends_with(STOPS) && len < self.typical * SHORT_WITH_STOP_PERCENT)
            || len < self.typical * VERY_SHORT_PERCENT
    }
}

/// 把下一行接到段落后面。
fn join(p: &mut String, next: &str) {
    let mut chars = p.chars().rev();
    let last = chars.next();
    let before = chars.next();
    let next_first = next.chars().next();
    let hyphenated = last == Some('-')
        && before.is_some_and(|c| c.is_ascii_alphabetic())
        && next_first.is_some_and(|c| c.is_ascii_lowercase());
    if hyphenated {
        p.pop();
    } else if !(last.is_some_and(is_wide) || next_first.is_some_and(is_wide)) {
        p.push(' ');
    }
    p.push_str(next);
}

/// 中日韩文字和全角标点：两边相接时不加空格。
fn is_wide(c: char) -> bool {
    ('\u{2E80}'..='\u{9FFF}').contains(&c)
        || ('\u{F900}'..='\u{FAFF}').contains(&c)
        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
        || ('\u{3000}'..='\u{303F}').contains(&c)
        || matches!(c, '“' | '”' | '‘' | '’' | '…' | '—')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lines: &[&str], typical: usize) -> Vec<String> {
        let mut p = Paragraphs::new(typical);
        for l in lines {
            p.line(l);
        }
        p.flush();
        p.out
            .into_iter()
            .filter_map(|b| match b {
                Block::Para(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hyphen_join_only_before_lowercase() {
        let lines = [
            "a long line of text that ends with some-",
            "thing and goes on and on and on into the",
            "well-known lights of the far Mid-",
            "Atlantic night.",
        ];
        assert_eq!(
            run(&lines, 40),
            [
                "a long line of text that ends with something and goes on and on and on into the well-known lights of the far Mid- Atlantic night."
            ]
        );
    }

    #[test]
    fn chinese_lines_join_without_space() {
        assert_eq!(
            run(&["　　他走到河边，看见一条", "小船。", "　　第二段。"], 12),
            ["他走到河边，看见一条小船。", "第二段。"]
        );
    }

    #[test]
    fn short_stop_line_ends_paragraph() {
        assert_eq!(
            run(
                &[
                    "The first paragraph runs across this line and",
                    "ends here.",
                    "The second one starts flush left."
                ],
                45
            ),
            [
                "The first paragraph runs across this line and ends here.",
                "The second one starts flush left."
            ]
        );
    }

    #[test]
    fn typical_length_percentile() {
        let lines: Vec<String> = ["ab", "abcd", "abcdefgh", "abcdefghij"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(typical_len(lines.iter()), 8);
        assert_eq!(typical_len(std::iter::empty()), DEFAULT_TYPICAL);
    }
}
