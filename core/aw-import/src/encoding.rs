// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! TXT 编码识别：先看 BOM，再试 UTF-8，最后用 chardetng 探测。

use encoding_rs::{Encoding, UTF_8};

/// 替换字符占比超过这个值时给出警告（0.1%）。
const LOSSY_WARN_RATIO: f64 = 0.001;
/// UTF-8 解码时替换字符占比低于这个值，认为它本来就是 UTF-8，只是有少量坏字节。
const UTF8_ACCEPT_RATIO: f64 = 0.01;

pub struct Decoded {
    pub text: String,
    /// 替换字符太多时的警告文字。
    pub warning: Option<String>,
}

pub fn decode(bytes: &[u8]) -> Decoded {
    if let Some((enc, bom_len)) = Encoding::for_bom(bytes) {
        return finish(enc, &bytes[bom_len..]);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Decoded {
            text: text.to_string(),
            warning: None,
        };
    }
    let (utf8, _) = UTF_8.decode_without_bom_handling(bytes);
    if replacement_ratio(&utf8) < UTF8_ACCEPT_RATIO {
        return finish(UTF_8, bytes);
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    finish(detector.guess(None, true), bytes)
}

fn finish(enc: &'static Encoding, bytes: &[u8]) -> Decoded {
    let (text, _) = enc.decode_without_bom_handling(bytes);
    let ratio = replacement_ratio(&text);
    let warning = (ratio > LOSSY_WARN_RATIO).then(|| {
        format!(
            "文件编码识别为 {}，有 {:.2}% 的字符无法解码，可能有乱码",
            enc.name(),
            ratio * 100.0
        )
    });
    Decoded {
        text: text.into_owned(),
        warning,
    }
}

fn replacement_ratio(text: &str) -> f64 {
    let total = text.chars().count();
    if total == 0 {
        return 0.0;
    }
    text.chars().filter(|c| *c == '\u{FFFD}').count() as f64 / total as f64
}
