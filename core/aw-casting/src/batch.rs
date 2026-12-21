// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 分批（设计 §3.2）：每批至多 `max_dialogue` 句台词，连同其间的旁白；
//! 最后一句台词后面的旁白（常是说话标签）留在本批；带上本批之前的 `context` 行作前文。

use crate::{Line, LineKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub chapter_id: i64,
    /// 本章里的批序号（从 0 开始）。
    pub no: u32,
    /// 本批第一行在本章行表里的位置（用来切规则线索）。
    pub start: usize,
    /// 前文（只作上下文，不要求输出）。
    pub context: Vec<Line>,
    pub lines: Vec<Line>,
}

impl Batch {
    pub fn dialogue_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.kind == LineKind::Dialogue)
            .count()
    }
}

/// 没有台词的章不出批。
pub fn make_batches(
    chapter_id: i64,
    lines: &[Line],
    max_dialogue: usize,
    context: usize,
) -> Vec<Batch> {
    let max = max_dialogue.max(1);
    let dialogue_at: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind == LineKind::Dialogue)
        .map(|(i, _)| i)
        .collect();
    let mut out = Vec::new();
    let mut start = 0;
    for no in 0..dialogue_at.len().div_ceil(max) {
        let end = dialogue_at
            .get((no + 1) * max)
            .copied()
            .unwrap_or(lines.len());
        out.push(Batch {
            chapter_id,
            no: u32::try_from(no).unwrap_or(u32::MAX),
            start,
            context: lines[start.saturating_sub(context)..start].to_vec(),
            lines: lines[start..end].to_vec(),
        });
        start = end;
    }
    out
}
