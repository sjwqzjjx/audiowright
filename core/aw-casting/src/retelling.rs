// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复述句后处理：整句以“‘开头的是某人在复述往事（引号里套引号），说话人沿用本批前一句
//! 非复述台词的说话人（Ruling：模型常把它判给被复述的人；按标注约定应归正在讲的人）。
//!
//! 不动的情况：本批开头就是复述句；规则从显式说话标签认出了说话人；英文以撇号开头的缩写
//! （`'Tis`、`'Ere`）或没有成对右引号的句子。改判的句子置信度压到 [`RETOLD_CONFIDENCE`]。

use crate::rules::{HintSource, RuleHint};
use crate::{Batch, LineCast};

/// 被后处理改判的句子的置信度上限（低于 0.8，界面会标出来请人看一眼）。
pub const RETOLD_CONFIDENCE: f32 = 0.7;

/// 英文里以撇号开头的常见缩写 / 方言省音（小写比较）。
const APOSTROPHE_WORDS: &[&str] = &[
    "tis", "twas", "twere", "twill", "twould", "em", "ere", "cause", "bout", "alf", "ave", "appen",
    "ome", "ope", "ow", "un",
];

pub(crate) fn retelling_follows_teller(
    batch: &Batch,
    hints: &[Option<RuleHint>],
    mut lines: Vec<Option<LineCast>>,
) -> Vec<Option<LineCast>> {
    let mut teller: Option<Option<String>> = None;
    for (i, (l, cast)) in batch.lines.iter().zip(lines.iter_mut()).enumerate() {
        let Some(cast) = cast else { continue };
        if !is_retelling(&l.text) {
            teller = Some(cast.speaker.clone());
            continue;
        }
        if has_explicit_tag(hints.get(i).and_then(Option::as_ref)) {
            continue;
        }
        if let Some(t) = &teller
            && cast.speaker != *t
        {
            cast.speaker = t.clone();
            cast.confidence = cast.confidence.min(RETOLD_CONFIDENCE);
        }
    }
    lines
}

fn has_explicit_tag(hint: Option<&RuleHint>) -> bool {
    hint.is_some_and(|h| {
        h.candidate.is_some()
            && matches!(h.source, Some(HintSource::TagBefore | HintSource::TagAfter))
    })
}

/// 外层引号紧跟内层引号，且内层引号成对（排除撇号缩写）。
pub fn is_retelling(text: &str) -> bool {
    let t = text.trim_start();
    let mut it = t.chars();
    let (Some(outer), Some(inner)) = (it.next(), it.next()) else {
        return false;
    };
    if !matches!(outer, '“' | '"' | '「') {
        return false;
    }
    let rest: &str = it.as_str();
    match inner {
        '『' => rest.contains('』'),
        '‘' => !starts_with_contraction(rest) && has_closing(rest, '’'),
        '\'' => !starts_with_contraction(rest) && has_closing(rest, '\''),
        _ => false,
    }
}

fn starts_with_contraction(rest: &str) -> bool {
    let word: String = rest
        .chars()
        .take_while(|c| c.is_alphabetic())
        .collect::<String>()
        .to_lowercase();
    !word.is_empty() && APOSTROPHE_WORDS.contains(&word.as_str())
}

/// `quote` 作为右引号出现：后面是空白、标点、外层右引号或结尾（不是字母，排除 don't 这类撇号）。
fn has_closing(rest: &str, quote: char) -> bool {
    let chars: Vec<char> = rest.chars().collect();
    chars
        .iter()
        .enumerate()
        .any(|(i, &c)| c == quote && i > 0 && chars.get(i + 1).is_none_or(|n| !n.is_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::is_retelling;

    #[test]
    fn detects_retelling() {
        assert!(is_retelling("“‘I wish,’ says he, ‘that I was.’"));
        assert!(is_retelling("\"'Why that?' I asks."));
        assert!(is_retelling("「『走吧』，他说。」"));
        assert!(!is_retelling("\"'Tis true,\" said Joe."));
        assert!(!is_retelling("\"'Ere, you!\""));
        assert!(!is_retelling("\"'Em as don't know.\""));
        assert!(!is_retelling("“‘Twas brillig."));
        assert!(!is_retelling("“走吧。”"));
    }
}
