// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 中文规范化规则。按顺序逐条替换；前面的规则把数字换成汉字后，后面的规则就不会再碰它们。

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::ctx::{
    compile, is_ascii_alnum, is_ascii_letter, is_digit, next_char, prev_char, replace_ctx,
};
use super::zh_num::{read_digits, read_grouped, read_number};

/// 数字 2 后面跟这些字时读“两”：两个、两年、两万。
const LIANG_CLASSIFIERS: &str = "个只位条张本件次天年岁斤两里头匹辆把块名人家间台部首种双对层节项句页周万千百亿米克小分秒杯碗瓶盒箱包袋份元倍";

/// 斜杠日期前面常见的词（`于3/5`），或后面常见的词（`3/5下午`）。
const DATE_BEFORE: &[&str] = &["于", "在", "从", "到", "至"];
const DATE_AFTER: &[&str] = &[
    "日", "号", "前", "后", "起", "上午", "下午", "晚", "早", "凌晨", "中午", "当天", "那天",
];

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| compile($pat));
    };
}

re!(ISO_DATE, r"(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})");
re!(DECADE, r"(\d{4}|\d{2})年代");
re!(YEAR, r"(\d{4})年");
re!(MONTH_DAY, r"(\d{1,2})月(?:(\d{1,2})([日号]))?");
re!(SLASH_DATE, r"(\d{1,2})/(\d{1,2})");
re!(TIME, r"(\d{1,2}):(\d{2})(?::(\d{2}))?");
re!(
    CURRENCY,
    r"([¥￥$])\s?(\d{1,3}(?:,\d{3})+(?:\.\d+)?|\d+(?:\.\d+)?)"
);
re!(GROUPED, r"-?\d{1,3}(?:,\d{3})+(?:\.\d+)?");
re!(PERCENT, r"(-?\d+(?:\.\d+)?)\s?[%％]");
re!(UNIT, r"(-?\d+(?:\.\d+)?)\s?(kg|km|cm|mm|°C|℃|m|g)");
re!(RANGE, r"(\d+(?:\.\d+)?)\s?[-–]\s?(\d+(?:\.\d+)?)");
re!(FRACTION, r"(\d+)/(\d+)");
re!(ORDINAL, r"第\s?(\d+)");
re!(NUMBER, r"-?\d+(?:\.\d+)?");

/// 中文规范化：日期时间、百分比、分数、序号、单位、整数，最后是符号。
pub fn normalize_zh(text: &str) -> String {
    let passes: [fn(&str) -> String; 15] = [
        fullwidth_digits,
        iso_date,
        decade,
        year,
        month_day,
        slash_date,
        time,
        currency,
        grouped,
        percent,
        unit,
        range,
        fraction,
        ordinal,
        number,
    ];
    let converted = passes.iter().fold(text.to_string(), |acc, pass| pass(&acc));
    symbols(&converted)
}

fn cap<'a>(caps: &'a Captures<'_>, i: usize) -> &'a str {
    caps.get(i).map_or("", |m| m.as_str())
}

fn num(s: &str) -> u32 {
    s.parse().unwrap_or(u32::MAX)
}

/// 按数值读（去掉前导零：日期里的 `03` 读“三”）。
fn int(s: &str) -> String {
    let trimmed = s.trim_start_matches('0');
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return read_number(&format!("0{trimmed}"), false);
    }
    read_number(trimmed, false)
}

/// 匹配两侧不能紧挨着别的数字（避免从长数字中间截一段）。
fn standalone(before: &str, after: &str) -> bool {
    !is_digit(prev_char(before)) && !is_digit(next_char(after))
}

/// 负号前面是字母或数字时它是连字符（`GPT-4`、`3-5`），不读“负”。
fn sign_ok(m: &str, before: &str) -> bool {
    !m.starts_with('-') || !is_ascii_alnum(prev_char(before))
}

fn fullwidth_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn valid_md(m: u32, d: u32) -> bool {
    (1..=12).contains(&m) && (1..=31).contains(&d)
}

fn iso_date(text: &str) -> String {
    replace_ctx(text, &ISO_DATE, |c, before, after| {
        let (m, d) = (num(cap(c, 2)), num(cap(c, 3)));
        (standalone(before, after) && valid_md(m, d)).then(|| {
            format!(
                "{}年{}月{}日",
                read_digits(cap(c, 1)),
                int(cap(c, 2)),
                int(cap(c, 3))
            )
        })
    })
}

fn decade(text: &str) -> String {
    replace_ctx(text, &DECADE, |c, before, _| {
        let y = cap(c, 1);
        let read = if y.len() == 4 { read_digits(y) } else { int(y) };
        (!is_digit(prev_char(before))).then(|| format!("{read}年代"))
    })
}

fn year(text: &str) -> String {
    replace_ctx(text, &YEAR, |c, before, _| {
        (!is_digit(prev_char(before))).then(|| format!("{}年", read_digits(cap(c, 1))))
    })
}

fn month_day(text: &str) -> String {
    replace_ctx(text, &MONTH_DAY, |c, before, _| {
        let m = num(cap(c, 1));
        if is_digit(prev_char(before)) || !(1..=12).contains(&m) {
            return None;
        }
        let day = match c.get(2) {
            Some(d) => format!("{}{}", int(d.as_str()), cap(c, 3)),
            None => String::new(),
        };
        Some(format!("{}月{day}", int(cap(c, 1))))
    })
}

fn slash_date(text: &str) -> String {
    replace_ctx(text, &SLASH_DATE, |c, before, after| {
        let (m, d) = (num(cap(c, 1)), num(cap(c, 2)));
        let isolated = standalone(before, after)
            && prev_char(before) != Some('/')
            && next_char(after) != Some('/');
        let context = DATE_BEFORE.iter().any(|w| before.ends_with(w))
            || DATE_AFTER.iter().any(|w| after.starts_with(w));
        if !(isolated && context && valid_md(m, d)) {
            return None;
        }
        let day_suffix = if after.starts_with('日') || after.starts_with('号') {
            ""
        } else {
            "日"
        };
        Some(format!(
            "{}月{}{day_suffix}",
            int(cap(c, 1)),
            int(cap(c, 2))
        ))
    })
}

fn time(text: &str) -> String {
    replace_ctx(text, &TIME, |c, before, after| {
        let (h, m) = (num(cap(c, 1)), num(cap(c, 2)));
        let sec = c.get(3).map(|s| num(s.as_str()));
        if !standalone(before, after) || h > 24 || m >= 60 || sec.is_some_and(|s| s >= 60) {
            return None;
        }
        let hour = if h == 2 {
            "两".to_string()
        } else {
            int(cap(c, 1))
        };
        let minute = match (m, sec) {
            (0, None) => "整".to_string(),
            (0, Some(_)) => "零分".to_string(),
            (1..=9, _) => format!("零{}分", int(&m.to_string())),
            _ => format!("{}分", int(&m.to_string())),
        };
        let second = sec.map_or(String::new(), |s| format!("{}秒", int(&s.to_string())));
        Some(format!("{hour}点{minute}{second}"))
    })
}

fn read_amount(s: &str) -> String {
    if s.contains(',') {
        read_grouped(s)
    } else {
        read_number(s, true)
    }
}

fn currency(text: &str) -> String {
    replace_ctx(text, &CURRENCY, |c, _, after| {
        let unit = if cap(c, 1) == "$" { "美元" } else { "元" };
        (!is_digit(next_char(after))).then(|| format!("{}{unit}", read_amount(cap(c, 2))))
    })
}

fn grouped(text: &str) -> String {
    replace_ctx(text, &GROUPED, |c, before, after| {
        let m = cap(c, 0);
        if !standalone(before, after) || !sign_ok(m, before) {
            return None;
        }
        Some(match m.strip_prefix('-') {
            Some(rest) => format!("负{}", read_grouped(rest)),
            None => read_grouped(m),
        })
    })
}

fn percent(text: &str) -> String {
    replace_ctx(text, &PERCENT, |c, before, _| {
        let n = cap(c, 1);
        (sign_ok(n, before) && !is_digit(prev_char(before)))
            .then(|| format!("百分之{}", read_number(n, false)))
    })
}

fn unit_name(u: &str) -> &'static str {
    match u {
        "kg" => "千克",
        "km" => "公里",
        "cm" => "厘米",
        "mm" => "毫米",
        "°C" | "℃" => "摄氏度",
        "m" => "米",
        _ => "克",
    }
}

fn unit(text: &str) -> String {
    replace_ctx(text, &UNIT, |c, before, after| {
        let n = cap(c, 1);
        let ok = sign_ok(n, before)
            && !is_digit(prev_char(before))
            && !is_ascii_letter(prev_char(before))
            && !is_ascii_letter(next_char(after));
        ok.then(|| format!("{}{}", read_number(n, true), unit_name(cap(c, 2))))
    })
}

fn short_int(s: &str) -> bool {
    s.split('.').next().is_some_and(|i| i.len() <= 4)
}

fn range(text: &str) -> String {
    replace_ctx(text, &RANGE, |c, before, after| {
        let (a, b) = (cap(c, 1), cap(c, 2));
        let p = prev_char(before);
        let ok = standalone(before, after) && !is_ascii_letter(p) && p != Some('-');
        (ok && short_int(a) && short_int(b)).then(|| format!("{}至{}", int(a), int(b)))
    })
}

fn fraction(text: &str) -> String {
    replace_ctx(text, &FRACTION, |c, before, after| {
        let isolated = standalone(before, after)
            && prev_char(before) != Some('/')
            && next_char(after) != Some('/');
        let den = cap(c, 2);
        (isolated && num(den) != 0).then(|| format!("{}分之{}", int(den), int(cap(c, 1))))
    })
}

fn ordinal(text: &str) -> String {
    replace_ctx(text, &ORDINAL, |c, _, after| {
        (!is_digit(next_char(after)) && next_char(after) != Some('.'))
            .then(|| format!("第{}", int(cap(c, 1))))
    })
}

fn number(text: &str) -> String {
    replace_ctx(text, &NUMBER, |c, before, after| {
        let m = cap(c, 0);
        let attached = is_ascii_letter(prev_char(before))
            || is_ascii_letter(next_char(after))
            || !sign_ok(m, before);
        if attached {
            return None;
        }
        let liang = next_char(after).is_some_and(|n| LIANG_CLASSIFIERS.contains(n));
        Some(read_number(m, liang))
    })
}

fn symbols(text: &str) -> String {
    text.replace("——", "，")
        .replace('—', "，")
        .replace(['~', '～'], "至")
        .replace('&', "和")
        .replace('#', "号")
        .replace('@', " at ")
}
