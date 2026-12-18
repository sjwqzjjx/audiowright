// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 文本规范化：把原文变成可以直接交给 TTS 的朗读文本。规则顺序固定：词典 → 语言规则 → 符号。

mod ctx;
mod zh;
mod zh_num;

use crate::Lang;

/// 规范化规则的版本。写进每一句；规则升级后打开项目时按版本批量重算。
pub const NORMALIZER_VERSION: u32 = 1;

/// 一本书的发音词典：原词 → 读法文本。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lexicon {
    entries: Vec<(String, String)>,
}

impl Lexicon {
    pub fn empty() -> Self {
        Self::default()
    }
}

/// 把原文规范化成朗读文本。顺序固定：发音词典 → 语言规则（含符号）。
pub fn normalize(text: &str, lang: Lang, _lexicon: &Lexicon) -> String {
    match lang {
        Lang::Zh => zh::normalize_zh(text),
        Lang::En => text.to_string(),
    }
}
