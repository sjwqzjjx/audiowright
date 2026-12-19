// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! cue 表：每章一行 `HH:MM:SS<TAB>章名`，时间取章节起点（向下取整到秒），与 M4B 章节一致。

use crate::Chapter;

/// 章名里的换行、制表符换成空格，首尾空白去掉（一章只占一行）。
fn one_line(title: &str) -> String {
    title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn hms(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

pub fn format_cue(chapters: &[Chapter]) -> String {
    chapters
        .iter()
        .map(|c| format!("{}\t{}\n", hms(c.start_ms), one_line(&c.title)))
        .collect()
}
