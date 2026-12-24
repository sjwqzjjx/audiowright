// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章节编号：读出“第二十二章”的数字，找出编号断档。

use std::sync::LazyLock;

use regex::Regex;

/// 断档提示里最多举几处例子。
const MAX_EXAMPLES: usize = 3;

/// 只看章和回；“节”常在章下重新编号。
static NUMBERED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("^第([一二三四五六七八九十百千万零〇两0-9０-９]+)[章回]").ok());

pub(crate) fn chapter_number(title: &str) -> Option<u64> {
    let found = NUMBERED.as_ref()?.captures(title.trim())?;
    parse(found.get(1)?.as_str())
}

/// 阿拉伯数字、“二十二”“一百零三”，以及逐位写的“一二三”。
fn parse(text: &str) -> Option<u64> {
    let (mut total, mut section, mut digits) = (0u64, 0u64, 0u64);
    for c in text.chars() {
        let unit = match c {
            '十' => 10,
            '百' => 100,
            '千' => 1000,
            '万' => {
                total = (section.checked_add(digits)?).checked_mul(10_000)?;
                (section, digits) = (0, 0);
                continue;
            }
            _ => {
                digits = digits.checked_mul(10)?.checked_add(digit(c)?)?;
                continue;
            }
        };
        section = section.checked_add(digits.max(1).checked_mul(unit)?)?;
        digits = 0;
    }
    total.checked_add(section)?.checked_add(digits)
}

fn digit(c: char) -> Option<u64> {
    match c {
        '零' | '〇' => Some(0),
        '两' => Some(2),
        '０'..='９' => Some(u64::from(c) - u64::from('０')),
        _ => c.to_digit(10).map(u64::from).or_else(|| {
            let at = "一二三四五六七八九".chars().position(|d| d == c)?;
            u64::try_from(at + 1).ok()
        }),
    }
}

/// 相邻两章编号往后跳时给一条提示。可能是标题没认出来，也可能原书就缺。
pub(crate) fn gap_warning<'a>(titles: impl Iterator<Item = &'a str>) -> Option<String> {
    let numbered: Vec<_> = titles
        .filter_map(|t| chapter_number(t).map(|n| (n, t)))
        .collect();
    let gaps: Vec<_> = numbered
        .windows(2)
        .filter(|w| w[1].0 > w[0].0.saturating_add(1))
        .map(|w| format!("“{}”之后是“{}”", w[0].1, w[1].1))
        .collect();
    if gaps.is_empty() {
        return None;
    }
    let more = if gaps.len() > MAX_EXAMPLES { "等" } else { "" };
    Some(format!(
        "章节编号不连续，共 {} 处：{}{more}。可能是标题没有认出来（文字会并在上一章里），也可能原书缺章，请检查",
        gaps.len(),
        gaps[..gaps.len().min(MAX_EXAMPLES)].join("；")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers() {
        for (title, n) in [
            ("第22章、枪！", 22),
            ("第１２章", 12),
            ("第十章", 10),
            ("第二十二回 甲", 22),
            ("第一百零三章", 103),
            ("第两千零二十章", 2020),
            ("第一万零五章", 10_005),
            ("第一二三章", 123),
        ] {
            assert_eq!(chapter_number(title), Some(n), "{title}");
        }
        for title in ["第一节", "第三卷", "楔子", "第99999999999999999999999章"] {
            assert_eq!(chapter_number(title), None, "{title}");
        }
    }
}
