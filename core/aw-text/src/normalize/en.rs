// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 英文规范化规则：缩写 → 货币 → 时间 → 年代 → 序数 → 百分比 → 千分位 → 范围 → 分数 → 年份 → 数字 → 符号。

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::ctx::{
    compile, is_ascii_alnum, is_ascii_letter, is_digit, next_char, prev_char, replace_ctx,
};
use super::en_num::{
    cardinal, digits, fraction as read_fraction, number as read_number, ordinalize, pluralize,
    year as read_year,
};

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| compile($pat));
    };
}

re!(
    ABBR,
    r"\b(Dr|Mr|Mrs|Ms|Prof|vs|etc|St|No)\.|\be\.g\.|\bi\.e\."
);
re!(HASH_NUM, r"#(\d)");
re!(
    CURRENCY,
    r"([$£€])(\d{1,3}(?:,\d{3})+|\d+)(?:\.(\d+))?(?:\s?(thousand|million|billion|trillion|bn|K|k|M|B)\b)?"
);
re!(
    TIME,
    r"(\d{1,2}):(\d{2})(?:\s?(?:([AaPp])\.[Mm]\.|([AaPp])[Mm]\b))?"
);
re!(DECADE, r"'?(\d{4}|\d{2})s\b");
re!(ORDINAL, r"(\d+)(st|nd|rd|th)\b");
re!(PERCENT, r"(-?\d+(?:\.\d+)?)%");
re!(GROUPED, r"\d{1,3}(?:,\d{3})+(?:\.\d+)?");
re!(RANGE, r"(\d+)\s?[-–~]\s?(\d+)");
re!(FRACTION, r"(\d+)/(\d+)");
re!(YEAR, r"\d{4}");
re!(NUMBER, r"-?\d+(?:\.\d+)?");

pub fn normalize_en(text: &str) -> String {
    let passes: [fn(&str) -> String; 13] = [
        abbreviations,
        hash_number,
        currency,
        time,
        decade,
        ordinal,
        percent,
        grouped,
        range,
        fraction,
        year,
        number,
        symbols,
    ];
    passes.iter().fold(text.to_string(), |acc, pass| pass(&acc))
}

fn cap<'a>(caps: &'a Captures<'_>, i: usize) -> &'a str {
    caps.get(i).map_or("", |m| m.as_str())
}

fn parse(s: &str) -> u64 {
    s.chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn standalone(before: &str, after: &str) -> bool {
    !is_digit(prev_char(before)) && !is_digit(next_char(after))
}

/// 数字紧贴字母（MP3、H2O、GPT-4、COVID-19）时不读。
fn attached(m: &str, before: &str, after: &str) -> bool {
    let p = prev_char(before);
    is_ascii_letter(p)
        || is_ascii_letter(next_char(after))
        || (m.starts_with('-') && is_ascii_alnum(p))
        || (p == Some('-') && is_ascii_letter(prev_char(&before[..before.len() - 1])))
}

fn abbreviations(text: &str) -> String {
    replace_ctx(text, &ABBR, |c, before, after| {
        let word = match cap(c, 0) {
            "e.g." => "for example",
            "i.e." => "that is",
            "Dr." => "Doctor",
            "Mr." => "Mister",
            "Mrs." => "Missus",
            "Ms." => "Miz",
            "Prof." => "Professor",
            "vs." => "versus",
            "etc." => "et cetera",
            "St." => saint_or_street(before, after),
            "No." if after.trim_start().starts_with(|c: char| c.is_ascii_digit()) => "number",
            _ => return None,
        };
        Some(word.to_string())
    })
}

/// St. 后面跟大写词、前面几个词里没有门牌号时是 Saint，否则是 Street。
fn saint_or_street(before: &str, after: &str) -> &'static str {
    let next_upper = after
        .strip_prefix(' ')
        .and_then(|a| a.chars().next())
        .is_some_and(char::is_uppercase);
    let house_number = before
        .split_whitespace()
        .rev()
        .take(3)
        .any(|w| w.chars().all(|c| c.is_ascii_digit()));
    if next_upper && !house_number {
        "Saint"
    } else {
        "Street"
    }
}

fn hash_number(text: &str) -> String {
    HASH_NUM.replace_all(text, "number $1").into_owned()
}

fn scale_word(s: &str) -> &str {
    match s {
        "K" | "k" => "thousand",
        "M" => "million",
        "B" | "bn" => "billion",
        other => other,
    }
}

fn currency_unit(symbol: &str, plural: bool) -> &'static str {
    match (symbol, plural) {
        ("£", true) => "pounds",
        ("£", false) => "pound",
        ("€", true) => "euros",
        ("€", false) => "euro",
        (_, true) => "dollars",
        (_, false) => "dollar",
    }
}

fn currency(text: &str) -> String {
    replace_ctx(text, &CURRENCY, |c, _, _| {
        let symbol = cap(c, 1);
        let whole = parse(cap(c, 2));
        let frac = c.get(3).map(|m| m.as_str());
        let scale = c.get(4).map(|m| scale_word(m.as_str()));
        let amount = match frac {
            Some(f) => format!("{} point {}", cardinal(whole), digits(f)),
            None => cardinal(whole),
        };
        Some(match (scale, frac) {
            (Some(s), _) => format!("{amount} {s} {}", currency_unit(symbol, true)),
            (None, Some(f)) if f.len() == 2 => {
                let minor = if symbol == "£" { "pence" } else { "cents" };
                let unit = currency_unit(symbol, whole != 1);
                format!(
                    "{} {unit} and {} {minor}",
                    cardinal(whole),
                    cardinal(parse(f))
                )
            }
            (None, Some(_)) => format!("{amount} {}", currency_unit(symbol, true)),
            (None, None) => format!("{amount} {}", currency_unit(symbol, whole != 1)),
        })
    })
}

fn time(text: &str) -> String {
    replace_ctx(text, &TIME, |c, before, after| {
        let (h, m) = (parse(cap(c, 1)), parse(cap(c, 2)));
        if !standalone(before, after) || h > 24 || m >= 60 {
            return None;
        }
        let ampm = c
            .get(3)
            .or(c.get(4))
            .map(|x| x.as_str().to_ascii_lowercase());
        let minutes = match (m, &ampm) {
            (0, Some(_)) => String::new(),
            (0, None) => " o'clock".to_string(),
            (1..=9, _) => format!(" oh {}", cardinal(m)),
            _ => format!(" {}", cardinal(m)),
        };
        let suffix = ampm.map_or(String::new(), |a| format!(" {a} m"));
        Some(format!("{}{minutes}{suffix}", cardinal(h)))
    })
}

fn decade(text: &str) -> String {
    replace_ctx(text, &DECADE, |c, before, _| {
        let y = cap(c, 1);
        if is_ascii_alnum(prev_char(before)) {
            return None;
        }
        let words = if y.len() == 4 {
            read_year(parse(y))
        } else {
            cardinal(parse(y))
        };
        Some(pluralize(&words))
    })
}

fn ordinal(text: &str) -> String {
    replace_ctx(text, &ORDINAL, |c, before, _| {
        (!is_ascii_alnum(prev_char(before))).then(|| ordinalize(&cardinal(parse(cap(c, 1)))))
    })
}

fn percent(text: &str) -> String {
    replace_ctx(text, &PERCENT, |c, before, after| {
        let n = cap(c, 1);
        (!attached(n, before, after) && !is_digit(prev_char(before)))
            .then(|| format!("{} percent", read_number(n)))
    })
}

fn grouped(text: &str) -> String {
    replace_ctx(text, &GROUPED, |c, before, after| {
        let m = cap(c, 0);
        if !standalone(before, after) || attached(m, before, after) {
            return None;
        }
        let words = match m.split_once('.') {
            Some((int_part, f)) => format!("{} point {}", cardinal(parse(int_part)), digits(f)),
            None => cardinal(parse(m)),
        };
        Some(words)
    })
}

fn range(text: &str) -> String {
    replace_ctx(text, &RANGE, |c, before, after| {
        let (a, b) = (cap(c, 1), cap(c, 2));
        let ok = standalone(before, after)
            && !attached(a, before, after)
            && prev_char(before) != Some('-')
            && a.len() <= 4
            && b.len() <= 4;
        ok.then(|| format!("{} to {}", read_number(a), read_number(b)))
    })
}

fn fraction(text: &str) -> String {
    replace_ctx(text, &FRACTION, |c, before, after| {
        let den = parse(cap(c, 2));
        let ok = standalone(before, after)
            && !attached(cap(c, 0), before, after)
            && prev_char(before) != Some('/')
            && next_char(after) != Some('/')
            && den > 1;
        ok.then(|| read_fraction(parse(cap(c, 1)), den))
    })
}

fn year(text: &str) -> String {
    replace_ctx(text, &YEAR, |c, before, after| {
        let n = parse(cap(c, 0));
        let p = prev_char(before);
        let nx = next_char(after);
        let decimal_or_grouped = matches!(nx, Some('.' | ',')) && is_digit(after.chars().nth(1));
        let ok = standalone(before, after)
            && !attached(cap(c, 0), before, after)
            && !matches!(p, Some('$' | '£' | '€' | '.' | ',' | '-'))
            && !matches!(nx, Some('%'))
            && !decimal_or_grouped
            && (1000..=2099).contains(&n);
        ok.then(|| read_year(n))
    })
}

fn number(text: &str) -> String {
    replace_ctx(text, &NUMBER, |c, before, after| {
        let m = cap(c, 0);
        (!attached(m, before, after)).then(|| read_number(m))
    })
}

fn symbols(text: &str) -> String {
    text.replace("——", ", ")
        .replace('—', ", ")
        .replace('&', "and")
        .replace('@', " at ")
        .replace(['~', '～'], " to ")
}
