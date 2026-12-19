// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 分句与超长切分。

use crate::Lang;

/// 中文每句最多字数（M0 实测 240 字长句让峰值内存到 12–17 GB）。
pub const MAX_ZH_CHARS: usize = 120;
/// 英文每句最多词数。
pub const MAX_EN_WORDS: usize = 60;

/// 英文里点号后不断句的缩写（小写比较）。
const EN_ABBREVIATIONS: &[&str] = &[
    "mr.", "mrs.", "ms.", "dr.", "st.", "jr.", "sr.", "prof.", "vs.", "etc.", "e.g.", "i.e.",
    "no.", "u.s.", "u.k.", "mt.", "gen.", "col.", "capt.", "lt.", "sgt.", "rev.", "fig.", "inc.",
    "ltd.", "co.", "a.m.", "p.m.",
];

/// 句末之后可以并进本句的右引号、右括号。
const CLOSERS: &[char] = &['”', '’', '」', '』', '）', ')', '】', '》', '〉', ']'];

/// 按中英文标点把一段文字切成句子。返回的句子去掉首尾空白，不含空句。
/// 中文：`。！？!?` 和单个 `…` 是断点，`……`、`——` 不断，夹在中文之间的半角 `.` 也断；英文：`. ! ?` 后跟空白和大写字母（或引号）才断，
/// 避开缩写、首字母、小数和省略号。
pub fn split_sentences(text: &str, lang: Lang) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        match break_after(&chars, i, lang) {
            Some(end) => {
                push_trimmed(&mut out, &chars[start..end]);
                start = end;
                i = end;
            }
            None => i += 1,
        }
    }
    push_trimmed(&mut out, &chars[start..]);
    out
}

fn push_trimmed(out: &mut Vec<String>, chars: &[char]) {
    let s: String = chars.iter().collect();
    let t = s.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
}

/// 如果 `i` 处开始一个句末，返回本句结束位置（不含）。
fn break_after(chars: &[char], i: usize, lang: Lang) -> Option<usize> {
    let c = chars[i];
    // 省略号由 `…` / `.` 连写而成时，只在连写的第一个字符处判断一次
    if matches!(c, '…' | '.') && i > 0 && chars[i - 1] == c {
        return None;
    }
    let run_end = run_end(chars, i, c);
    let is_break = match c {
        '。' | '！' | '？' | '!' | '?' => true,
        '…' => run_end - i == 1,
        '.' if run_end - i != 1 => false,
        '.' => match lang {
            Lang::En => !is_abbreviation(chars, i),
            Lang::Zh => zh_halfwidth_period(chars, i),
        },
        _ => false,
    };
    if !is_break {
        return None;
    }
    // 并进连在一起的句末标点（“？！”）和右引号、右括号
    let mut end = i + 1;
    while end < chars.len() && matches!(chars[end], '。' | '！' | '？' | '!' | '?') {
        end += 1;
    }
    end = absorb_closers(chars, end);
    match lang {
        Lang::Zh => Some(end),
        Lang::En => en_boundary_ok(chars, end).then_some(end),
    }
}

/// 中文里的半角句点（低质量 TXT 常见）：前面是中文、后面是中文 / 右引号 / 段尾时当句末。
/// 前面是英文字母或数字（`Dr.`、`3.5`）、后面是空白时都不断。
fn zh_halfwidth_period(chars: &[char], i: usize) -> bool {
    let wide = |c: char| !c.is_ascii() && !c.is_whitespace();
    let prev_ok = i > 0 && wide(chars[i - 1]);
    let next_ok = chars
        .get(i + 1)
        .is_none_or(|&n| wide(n) || CLOSERS.contains(&n));
    prev_ok && next_ok
}

fn run_end(chars: &[char], i: usize, c: char) -> usize {
    let mut j = i;
    while j < chars.len() && chars[j] == c {
        j += 1;
    }
    j
}

fn absorb_closers(chars: &[char], mut end: usize) -> usize {
    loop {
        match chars.get(end) {
            Some(c) if CLOSERS.contains(c) => end += 1,
            // 直引号：后面是空白或段尾时当作右引号
            Some('"' | '\'') if chars.get(end + 1).is_none_or(|n| n.is_whitespace()) => end += 1,
            _ => return end,
        }
    }
}

/// 英文句末之后必须是段尾，或空白 + 大写字母 / 引号 / 括号 / 数字 / 非 ASCII 字符。
fn en_boundary_ok(chars: &[char], end: usize) -> bool {
    let mut j = end;
    if j >= chars.len() {
        return true;
    }
    if !chars[j].is_whitespace() {
        return !chars[j].is_ascii();
    }
    while j < chars.len() && chars[j].is_whitespace() {
        j += 1;
    }
    match chars.get(j) {
        None => true,
        Some(n) => {
            n.is_uppercase() || n.is_ascii_digit() || "\"'“‘([".contains(*n) || !n.is_ascii()
        }
    }
}

/// `.` 前面的词是缩写、单个首字母或小数时不断句。
fn is_abbreviation(chars: &[char], dot: usize) -> bool {
    if chars.get(dot + 1).is_some_and(|c| c.is_ascii_digit()) {
        return true;
    }
    let mut s = dot;
    while s > 0 && !chars[s - 1].is_whitespace() && !"\"'“‘(".contains(chars[s - 1]) {
        s -= 1;
    }
    let word: String = chars[s..=dot].iter().collect::<String>().to_lowercase();
    if EN_ABBREVIATIONS.contains(&word.as_str()) {
        return true;
    }
    // 单个大写首字母，如 "J. K. Rowling"
    dot - s == 1 && chars[s].is_uppercase()
}

/// 超长切分：超过上限时依次在 `；;`、`，,`、`、` 处切，取最接近一半的位置，递归；没有标点就均分硬切。
pub fn limit_length(text: &str, lang: Lang) -> Vec<String> {
    let mut out = Vec::new();
    limit_into(text, lang, &mut out);
    out
}

const CUT_CLASSES: &[&[char]] = &[&['；', ';'], &['，', ','], &['、']];

fn measure(text: &str, lang: Lang) -> usize {
    match lang {
        Lang::Zh => text.chars().filter(|c| !c.is_whitespace()).count(),
        Lang::En => text.split_whitespace().count(),
    }
}

fn limit_of(lang: Lang) -> usize {
    match lang {
        Lang::Zh => MAX_ZH_CHARS,
        Lang::En => MAX_EN_WORDS,
    }
}

fn limit_into(text: &str, lang: Lang, out: &mut Vec<String>) {
    let total = measure(text, lang);
    if total <= limit_of(lang) {
        if !text.trim().is_empty() {
            out.push(text.trim().to_string());
        }
        return;
    }
    match best_cut(text, lang, total) {
        Some(pos) => {
            limit_into(&text[..pos], lang, out);
            limit_into(&text[pos..], lang, out);
        }
        None => hard_cut(text, lang, total, out),
    }
}

/// 在第一类有可用切点的标点里，找切开后左半最接近一半的字节位置（切在标点之后）。
/// 一次遍历累加前缀长度，O(n)；原来每个候选都从头量一遍，整章一行时是平方复杂度。
fn best_cut(text: &str, lang: Lang, total: usize) -> Option<usize> {
    let half = total / 2;
    // 切点之后必须还有非空白内容
    let content_end = text.trim_end().len();
    for class in CUT_CLASSES {
        let mut count = 0;
        let mut prev_ws = true;
        let mut best: Option<(usize, usize)> = None; // (与一半的差, 位置)
        for (b, c) in text.char_indices() {
            let ws = c.is_whitespace();
            let starts_unit = match lang {
                Lang::Zh => !ws,
                Lang::En => !ws && prev_ws,
            };
            count += usize::from(starts_unit);
            prev_ws = ws;
            let pos = b + c.len_utf8();
            if class.contains(&c) && pos < content_end {
                let diff = count.abs_diff(half);
                if best.is_none_or(|(d, _)| diff < d) {
                    best = Some((diff, pos));
                }
            }
        }
        if let Some((_, pos)) = best {
            return Some(pos);
        }
    }
    None
}

/// 没有标点可切：按上限均分成 ceil(total / limit) 段。英文按词边界切。
fn hard_cut(text: &str, lang: Lang, total: usize, out: &mut Vec<String>) {
    let limit = limit_of(lang);
    let pieces = total.div_ceil(limit);
    let per = total.div_ceil(pieces);
    let mut count = 0;
    let mut start = 0;
    let mut prev_ws = true;
    for (b, c) in text.char_indices() {
        let starts_unit = match lang {
            Lang::Zh => !c.is_whitespace(),
            Lang::En => !c.is_whitespace() && prev_ws,
        };
        prev_ws = c.is_whitespace();
        if starts_unit {
            if count > 0 && count % per == 0 && b > start {
                push_str_trimmed(out, &text[start..b]);
                start = b;
            }
            count += 1;
        }
    }
    push_str_trimmed(out, &text[start..]);
}

fn push_str_trimmed(out: &mut Vec<String>, s: &str) {
    let t = s.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ws(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    #[test]
    fn zh_basic() {
        assert_eq!(
            split_sentences("你好。我很好！真的吗？", Lang::Zh),
            vec!["你好。", "我很好！", "真的吗？"]
        );
    }

    #[test]
    fn zh_ellipsis_not_split() {
        assert_eq!(split_sentences("他……走了。", Lang::Zh), vec!["他……走了。"]);
        assert_eq!(split_sentences("他——走了。", Lang::Zh), vec!["他——走了。"]);
    }

    #[test]
    fn zh_closing_quote_attached() {
        assert_eq!(
            split_sentences("他说：“走。”然后走了。", Lang::Zh),
            vec!["他说：“走。”", "然后走了。"]
        );
        assert_eq!(
            split_sentences("（真的。）好。", Lang::Zh),
            vec!["（真的。）", "好。"]
        );
    }

    #[test]
    fn en_abbrev() {
        assert_eq!(
            split_sentences("Mr. Smith met Dr. Chen. They left.", Lang::En),
            vec!["Mr. Smith met Dr. Chen.", "They left."]
        );
        assert_eq!(
            split_sentences("See e.g. Bob. Then go.", Lang::En),
            vec!["See e.g. Bob.", "Then go."]
        );
    }

    #[test]
    fn en_decimal_and_ellipsis() {
        assert_eq!(
            split_sentences("It costs 3.5 dollars. OK.", Lang::En),
            vec!["It costs 3.5 dollars.", "OK."]
        );
        assert_eq!(
            split_sentences("Wait... What? \"Yes!\" He ran.", Lang::En),
            vec!["Wait... What?", "\"Yes!\"", "He ran."]
        );
    }

    #[test]
    fn long_zh_split() {
        let clause = "这是一段用来测试的很长的句子内容";
        let text: String = (0..20).map(|_| format!("{clause}，")).collect::<String>() + "完。";
        let parts = limit_length(&text, Lang::Zh);
        assert!(parts.len() >= 3, "{parts:?}");
        for p in &parts {
            assert!(p.chars().count() <= MAX_ZH_CHARS, "{p}");
        }
        assert_eq!(strip_ws(&parts.concat()), strip_ws(&text));
    }

    #[test]
    fn hard_cut_no_punct() {
        let text = "啊".repeat(250);
        let parts = limit_length(&text, Lang::Zh);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.chars().count() <= MAX_ZH_CHARS));
        assert_eq!(parts.concat(), text);
    }

    #[test]
    fn short_text_untouched() {
        assert_eq!(limit_length("短句。", Lang::Zh), vec!["短句。"]);
    }

    #[test]
    fn long_en_split() {
        let text: String = (0..13)
            .map(|i| format!("word{i} alpha beta gamma delta, "))
            .collect::<String>()
            + "end.";
        let parts = limit_length(&text, Lang::En);
        for p in &parts {
            assert!(p.split_whitespace().count() <= MAX_EN_WORDS, "{p}");
        }
        assert!(parts.len() >= 2);
        assert_eq!(strip_ws(&parts.concat()), strip_ws(&text));
    }
}
