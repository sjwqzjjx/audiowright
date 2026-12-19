// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按段落检测语言，结果只在中 / 英两类里选。

use crate::Lang;

/// 少于这么多个非空白字符时直接沿用书的语言。
const MIN_CHARS: usize = 8;

/// 检测段落语言。太短时用 `fallback`；whatlang 给出中 / 英以外的结果时按文字系统判断。
/// 中文里夹几个英文单词仍然算中文：汉字占字母类字符的 30% 以上就判为中文。
pub fn detect_lang(text: &str, fallback: Lang) -> Lang {
    let non_ws = text.chars().filter(|c| !c.is_whitespace()).count();
    if non_ws < MIN_CHARS {
        return fallback;
    }
    let han = text.chars().filter(|c| is_han(*c)).count();
    let latin = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if han > 0 && han * 10 >= (han + latin) * 3 {
        return Lang::Zh;
    }
    match whatlang::detect_lang(text) {
        Some(whatlang::Lang::Cmn) => Lang::Zh,
        Some(whatlang::Lang::Eng) => Lang::En,
        _ if latin > han => Lang::En,
        _ => fallback,
    }
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_paragraph() {
        assert_eq!(
            detect_lang("天地玄黄，宇宙洪荒。日月盈昃，辰宿列张。", Lang::En),
            Lang::Zh
        );
    }

    #[test]
    fn english_paragraph() {
        assert_eq!(
            detect_lang(
                "It was the best of times, it was the worst of times.",
                Lang::Zh
            ),
            Lang::En
        );
    }

    #[test]
    fn chinese_with_english_words() {
        assert_eq!(
            detect_lang("他用iPhone给CEO发了一条很长的消息。", Lang::En),
            Lang::Zh
        );
    }

    #[test]
    fn short_uses_fallback() {
        assert_eq!(detect_lang("OK", Lang::Zh), Lang::Zh);
        assert_eq!(detect_lang("好的", Lang::En), Lang::En);
    }
}
