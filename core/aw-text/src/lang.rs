// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 语言：M1 只区分中文和英文。

/// 段落或书的语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// 存进数据库和传给 TTS 的代码。
    pub fn as_code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    /// 从代码解析；接受 "zh"、"zh-CN"、"en-US" 这类写法。
    pub fn from_code(code: &str) -> Option<Self> {
        let lower = code.trim().to_ascii_lowercase();
        if lower.starts_with("zh") || lower.starts_with("cmn") {
            Some(Self::Zh)
        } else if lower.starts_with("en") {
            Some(Self::En)
        } else {
            None
        }
    }
}
