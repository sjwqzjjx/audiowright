// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 发音词典：行内写法 `[[原词|读法]]` 和书级词典表。M1 只做“原词 → 读法文本”的直接替换。

use std::sync::LazyLock;

use regex::Regex;

use super::ctx::compile;

static INLINE: LazyLock<Regex> = LazyLock::new(|| compile(r"\[\[([^\[\]|]+)\|([^\[\]]*)\]\]"));

/// 一本书的发音词典。同一位置多个词都能匹配时取最长的。
#[derive(Debug, Clone, Default)]
pub struct Lexicon {
    pattern: Option<Regex>,
    readings: Vec<(String, String)>,
}

impl Lexicon {
    pub fn empty() -> Self {
        Self::default()
    }

    /// 由“原词 → 读法”条目建词典。空原词忽略；原词重复时保留第一条。
    pub fn new(entries: Vec<(String, String)>) -> Self {
        let mut readings: Vec<(String, String)> = Vec::new();
        for (term, reading) in entries {
            if !term.is_empty() && !readings.iter().any(|(t, _)| *t == term) {
                readings.push((term, reading));
            }
        }
        // 长词在前：正则的选择分支按书写顺序优先匹配
        readings.sort_by_key(|r| std::cmp::Reverse(r.0.chars().count()));
        let pattern = (!readings.is_empty()).then(|| {
            let alts: Vec<String> = readings.iter().map(|(t, _)| regex::escape(t)).collect();
            compile(&alts.join("|"))
        });
        Self { pattern, readings }
    }

    /// 文字里是否出现了词典里的词（用来统计改词典后受影响的句子）。
    pub fn matches(&self, text: &str) -> bool {
        self.pattern.as_ref().is_some_and(|p| p.is_match(text))
    }

    /// 先替换行内写法，再按词典表替换。
    pub fn apply(&self, text: &str) -> String {
        let inline = INLINE.replace_all(text, "$2").into_owned();
        let Some(pattern) = &self.pattern else {
            return inline;
        };
        pattern
            .replace_all(&inline, |caps: &regex::Captures<'_>| {
                let term = caps.get(0).map_or("", |m| m.as_str());
                self.readings
                    .iter()
                    .find(|(t, _)| t == term)
                    .map_or_else(|| term.to_string(), |(_, r)| r.clone())
            })
            .into_owned()
    }
}
