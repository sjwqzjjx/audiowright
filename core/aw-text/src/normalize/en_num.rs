// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 英文数字读法：基数、序数、年份、年代、小数、分数。

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SCALES: [&str; 7] = [
    "",
    "thousand",
    "million",
    "billion",
    "trillion",
    "quadrillion",
    "quintillion",
];

fn below_hundred(n: u64) -> String {
    let n = n as usize;
    if n < 20 {
        return ONES[n].to_string();
    }
    match n % 10 {
        0 => TENS[n / 10].to_string(),
        r => format!("{}-{}", TENS[n / 10], ONES[r]),
    }
}

fn below_thousand(n: u64) -> String {
    match (n / 100, n % 100) {
        (0, r) => below_hundred(r),
        (h, 0) => format!("{} hundred", ONES[h as usize]),
        (h, r) => format!("{} hundred {}", ONES[h as usize], below_hundred(r)),
    }
}

/// 基数词：`1234` → one thousand two hundred thirty-four。
pub fn cardinal(n: u64) -> String {
    if n == 0 {
        return ONES[0].to_string();
    }
    let mut parts = Vec::new();
    let mut rest = n;
    let mut scale = 0;
    while rest > 0 {
        let group = rest % 1000;
        if group > 0 {
            let word = below_thousand(group);
            parts.push(match SCALES.get(scale).copied().unwrap_or("") {
                "" => word,
                s => format!("{word} {s}"),
            });
        }
        rest /= 1000;
        scale += 1;
    }
    parts.reverse();
    parts.join(" ")
}

/// 逐位读：`123` → one two three。
pub fn digits(s: &str) -> String {
    s.chars()
        .filter_map(|c| c.to_digit(10))
        .map(|d| ONES[d as usize])
        .collect::<Vec<_>>()
        .join(" ")
}

/// 把最后一个词变成序数：twenty-one → twenty-first。
pub fn ordinalize(words: &str) -> String {
    let split = words.rfind([' ', '-']).map_or(0, |i| i + 1);
    let (head, last) = words.split_at(split);
    let ord = match last {
        "one" => "first".to_string(),
        "two" => "second".to_string(),
        "three" => "third".to_string(),
        "five" => "fifth".to_string(),
        "eight" => "eighth".to_string(),
        "nine" => "ninth".to_string(),
        "twelve" => "twelfth".to_string(),
        w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
        w => format!("{w}th"),
    };
    format!("{head}{ord}")
}

/// 复数化最后一个词：nineteen ninety → nineteen nineties。
pub fn pluralize(words: &str) -> String {
    match words.strip_suffix('y') {
        Some(stem) => format!("{stem}ies"),
        None => format!("{words}s"),
    }
}

/// 年份读法：1990 → nineteen ninety；2005 → two thousand five；1905 → nineteen oh five。
pub fn year(n: u64) -> String {
    let (hi, lo) = (n / 100, n % 100);
    if n.is_multiple_of(1000) || (2000..2010).contains(&n) {
        return cardinal(n);
    }
    match lo {
        0 => format!("{} hundred", below_hundred(hi)),
        1..=9 => format!("{} oh {}", below_hundred(hi), ONES[lo as usize]),
        _ => format!("{} {}", below_hundred(hi), below_hundred(lo)),
    }
}

/// 读一个数字串（可带负号、小数）。整数部分 ≥ 7 位且无小数时逐位读。
pub fn number(s: &str) -> String {
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (int_part, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let int_words = match int_part.parse::<u64>() {
        Ok(n) if int_part.len() < 7 || frac.is_some() => cardinal(n),
        _ => digits(int_part),
    };
    let mut out = if neg {
        format!("minus {int_words}")
    } else {
        int_words
    };
    if let Some(f) = frac {
        out.push_str(" point ");
        out.push_str(&digits(f));
    }
    out
}

/// 分数：1/2 one half；3/4 three quarters；2/3 two thirds。
pub fn fraction(num: u64, den: u64) -> String {
    let den_word = match den {
        2 => "half".to_string(),
        4 => "quarter".to_string(),
        d => ordinalize(&cardinal(d)),
    };
    let den_word = match (num, den) {
        (1, _) => den_word,
        (_, 2) => "halves".to_string(),
        _ => format!("{den_word}s"),
    };
    format!("{} {den_word}", cardinal(num))
}
