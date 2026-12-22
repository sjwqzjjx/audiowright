// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

/// 一行旁白是否为分隔线，或以明确的时间、地点切换提示开头。台词不参与判断。
pub fn is_scene_break(narration: &str) -> bool {
    let text = narration.trim();
    const PREFIXES: &[&str] = &[
        "次日",
        "翌日",
        "第二天",
        "与此同时",
        "與此同時",
        "另一边",
        "另一邊",
        "数日后",
        "數日後",
        "Meanwhile,",
        "The next morning",
        "The following day",
        "Later that day",
    ];
    if PREFIXES.iter().any(|prefix| text.starts_with(prefix)) {
        return true;
    }
    let mut marks = 0;
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        if !matches!(c, '*' | '＊' | '#' | '—' | '-' | '·' | '•' | '※') {
            return false;
        }
        marks += 1;
    }
    marks >= 3
}
