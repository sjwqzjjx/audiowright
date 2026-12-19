// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 中文数字读法：按数值读、逐位读、小数、负数。

const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const SMALL_UNITS: [&str; 4] = ["", "十", "百", "千"];
const BIG_UNITS: [&str; 5] = ["", "万", "亿", "万亿", "亿亿"];

/// 逐位读：`007` → 零零七。非数字字符原样保留。
pub fn read_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c.to_digit(10) {
            Some(d) => DIGITS[d as usize].to_string(),
            None => c.to_string(),
        })
        .collect()
}

/// 四位以内一节的读法，不带开头的“零”。`1010` → 一千零一十。
fn read_section(n: u64) -> String {
    let mut out = String::new();
    let mut pending_zero = false;
    for pos in (0..4).rev() {
        let d = (n / 10u64.pow(pos)) % 10;
        if d == 0 {
            pending_zero = !out.is_empty();
            continue;
        }
        if pending_zero {
            out.push('零');
            pending_zero = false;
        }
        out.push_str(DIGITS[d as usize]);
        out.push_str(SMALL_UNITS[pos as usize]);
    }
    out
}

/// 按数值读整数：`10086` → 一万零八十六，`12` → 十二。不做“两”的替换。
pub fn read_int(n: u64) -> String {
    if n == 0 {
        return DIGITS[0].to_string();
    }
    let mut groups = Vec::new();
    let mut rest = n;
    while rest > 0 {
        groups.push(rest % 10_000);
        rest /= 10_000;
    }
    let mut out = String::new();
    let mut need_zero = false;
    for (i, &g) in groups.iter().enumerate().rev() {
        if g == 0 {
            need_zero = !out.is_empty();
            continue;
        }
        if !out.is_empty() && (need_zero || g < 1000) {
            out.push('零');
        }
        need_zero = false;
        out.push_str(&read_section(g));
        out.push_str(BIG_UNITS.get(i).copied().unwrap_or(""));
    }
    match out.strip_prefix("一十") {
        Some(rest) => format!("十{rest}"),
        None => out,
    }
}

/// 整数开头的“二”在百、千、万、亿前读“两”：200 → 两百，2000 → 两千。
pub fn read_int_leading_liang(n: u64) -> String {
    let s = read_int(n);
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some('二'), Some('百' | '千' | '万' | '亿')) => {
            format!("两{}", &s['二'.len_utf8()..])
        }
        _ => s,
    }
}

/// 读一个十进制数字串（可带负号、小数）。`liang` 为真且整数部分正好是 2 时读“两”。
/// 整数部分有前导零（`007`）或 ≥ 7 位时逐位读。数字太大无法解析时也逐位读。
pub fn read_number(s: &str, liang: bool) -> String {
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (int_part, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let mut out = String::new();
    if neg {
        out.push('负');
    }
    out.push_str(&read_int_str(int_part, liang && frac.is_none()));
    if let Some(f) = frac {
        out.push('点');
        out.push_str(&read_digits(f));
    }
    out
}

/// 位数达到这个数且没有分隔符时，当成电话、编号逐位读。
pub const LONG_DIGITS: usize = 7;

fn read_int_str(int_part: &str, liang: bool) -> String {
    let leading_zero = int_part.len() > 1 && int_part.starts_with('0');
    if leading_zero || int_part.len() >= LONG_DIGITS {
        return read_digits(int_part);
    }
    match int_part.parse::<u64>() {
        Ok(2) if liang => "两".to_string(),
        Ok(n) => read_int_leading_liang(n),
        Err(_) => read_digits(int_part),
    }
}

/// 读带千分位逗号的数：`1,234,567` → 一百二十三万四千五百六十七。
pub fn read_grouped(s: &str) -> String {
    let plain: String = s.chars().filter(|c| *c != ',').collect();
    let (int_part, frac) = match plain.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (plain.clone(), None),
    };
    let mut out = match int_part.parse::<u64>() {
        Ok(n) => read_int_leading_liang(n),
        Err(_) => read_digits(&int_part),
    };
    if let Some(f) = frac {
        out.push('点');
        out.push_str(&read_digits(&f));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        assert_eq!(read_int(10086), "一万零八十六");
        assert_eq!(read_int(100_100), "十万零一百");
        assert_eq!(read_int(100_000_000), "一亿");
        assert_eq!(read_int(100_000_001), "一亿零一");
        assert_eq!(read_int(1_000_010_000), "十亿零一万");
        assert_eq!(read_int(15), "十五");
    }

    #[test]
    fn numbers() {
        assert_eq!(read_number("-3.5", false), "负三点五");
        assert_eq!(read_number("2", true), "两");
        assert_eq!(read_number("2.0", true), "二点零");
        assert_eq!(
            read_number("99999999999999999999999", false)
                .chars()
                .count(),
            23
        );
    }
}
