// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! quick-xml 的小工具：宽松的读取器、属性、实体。

use quick_xml::events::{BytesRef, BytesStart};
use quick_xml::{Reader, XmlVersion};

/// 宽松读取器：不检查结束标签是否匹配、允许裸 `&`（EPUB 里的 XHTML 不总是规范的）。
pub fn reader(src: &str) -> Reader<&[u8]> {
    let mut r = Reader::from_str(src);
    let cfg = r.config_mut();
    cfg.check_end_names = false;
    cfg.allow_unmatched_ends = true;
    cfg.allow_dangling_amp = true;
    r
}

/// 元素的本地名（去掉命名空间前缀），小写。
pub fn local_name(e: &BytesStart<'_>) -> String {
    e.local_name().as_ref().to_ascii_lowercase()
}

pub fn end_local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or("").to_ascii_lowercase()
}

/// 按本地名取属性值（`epub:type` 用 "type" 取）。实体解码失败时用原始值。
pub fn attr(e: &BytesStart<'_>, key: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        let name = a.key.local_name().as_ref().to_ascii_lowercase();
        (name == key).then(|| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| a.value.clone().into_owned())
        })
    })
}

/// 解析实体引用：数字引用和常见的 HTML 命名实体；不认识的原样保留。
pub fn resolve_ref(r: &BytesRef<'_>) -> String {
    if let Ok(Some(c)) = r.resolve_char_ref() {
        return c.to_string();
    }
    let name = r.xml10_content();
    match named_entity(&name) {
        Some(s) => s.to_string(),
        None => format!("&{name};"),
    }
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" | "ensp" | "emsp" | "thinsp" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "middot" => "·",
        "bull" => "•",
        "laquo" => "«",
        "raquo" => "»",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "times" => "×",
        "divide" => "÷",
        "deg" => "°",
        _ => return None,
    })
}

/// 合并空白：连续空白变成一个空格。含换行的空白两边都是中日韩文字时去掉（源文件排版换行）。
pub fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending: Option<bool> = None; // Some(是否含换行)
    for c in s.chars() {
        if c.is_whitespace() {
            if !out.is_empty() {
                let newline = matches!(c, '\n' | '\r');
                pending = Some(pending.unwrap_or(false) || newline);
            }
            continue;
        }
        if let Some(newline) = pending.take() {
            let cjk_join = newline && is_cjk(c) && out.chars().next_back().is_some_and(is_cjk);
            if !cjk_join {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

fn is_cjk(c: char) -> bool {
    ('\u{2E80}'..='\u{9FFF}').contains(&c)
        || ('\u{F900}'..='\u{FAFF}').contains(&c)
        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}
