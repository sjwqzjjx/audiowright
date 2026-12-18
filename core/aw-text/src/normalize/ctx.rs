// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 带上下文判断的正则替换：regex 不支持前后断言，由回调看匹配前后的文字决定是否替换。

use regex::{Captures, Regex};

/// 对每个匹配调用 `f(caps, 匹配前的文字, 匹配后的文字)`，返回 `Some` 就替换，`None` 保留原文。
pub fn replace_ctx(
    text: &str,
    re: &Regex,
    f: impl Fn(&Captures<'_>, &str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let Some(m) = caps.get(0) else { continue };
        if let Some(rep) = f(&caps, &text[..m.start()], &text[m.end()..]) {
            out.push_str(&text[last..m.start()]);
            out.push_str(&rep);
            last = m.end();
        }
    }
    out.push_str(&text[last..]);
    out
}

pub fn prev_char(before: &str) -> Option<char> {
    before.chars().next_back()
}

pub fn next_char(after: &str) -> Option<char> {
    after.chars().next()
}

pub fn is_digit(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_digit())
}

pub fn is_ascii_letter(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphabetic())
}

pub fn is_ascii_alnum(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric())
}

/// 编译静态正则。所有调用处的模式都是字面量，由单元测试覆盖，失败属于编程错误。
pub fn compile(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("静态正则必须合法")
}
