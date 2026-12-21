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

/// 同章内遇到明确的分隔线或时间、地点切换提示时重置前文。
pub fn starts_scene(line: &Line) -> bool {
    line.kind == LineKind::Narration && aw_text::is_scene_break(&line.text)
}

/// 限制单条背景叙述的长度，同时保留两头的说话标签和动作。正文与台词原样存储。
fn excerpt(line: &Line) -> Line {
    let mut out = line.clone();
    if line.kind == LineKind::Narration && line.text.chars().count() > 1200 {
        let head: String = line.text.chars().take(480).collect();
        let tail: String = line.text.chars().rev().take(720).collect();
        out.text = format!("{head} […] {}", tail.chars().rev().collect::<String>());
    }
    out
}

/// 以场景、台词数和字符预算共同分批。一个引号单元永远不拆开，单个超长单元可超出软上限。
pub fn make_batches(
    chapter_id: i64,
    lines: &[Line],
    max_dialogue: usize,
    context: usize,
) -> Vec<Batch> {
    let max = max_dialogue.max(1);
    let mut out = Vec::new();
    let mut scene_start = 0;
    let mut start = 0;
    let mut dialogue = 0;
    let mut chars = 0;
    for end in 0..=lines.len() {
        let next = lines.get(end);
        let boundary = next.is_none_or(starts_scene);
        let cost = next.map_or(0, |line| {
            let n = line.text.chars().count();
            if line.kind == LineKind::Narration {
                n.min(1205)
            } else {
                n
            }
        });
        // 长篇连续旁白只保留靠近台词的片段。紧跟台词的第一行旁白可能是说话标签，
        // 和单个超长引号一样允许越过软上限。start 始终指向原行表以便切规则提示。
        let split = next.is_some_and(|l| match l.kind {
            LineKind::Dialogue => dialogue > 0 && (dialogue >= max || chars + cost > 8000),
            LineKind::Narration => {
                chars + cost > 8000 && end > start && lines[end - 1].kind == LineKind::Narration
            }
        });
        if boundary || split {
            if dialogue > 0 {
                let mut ctx = Vec::new();
                let mut size = 0;
                for line in lines[scene_start..start].iter().rev().take(context) {
                    let l = excerpt(line);
                    size += l.text.chars().count();
                    if size > 2000 {
                        break;
                    }
                    ctx.push(l);
                }
                ctx.reverse();
                out.push(Batch {
                    chapter_id,
                    no: out.len() as u32,
                    start,
                    context: ctx,
                    lines: lines[start..end].iter().map(excerpt).collect(),
                });
            }
            if boundary {
                scene_start = end;
            }
            start = end;
            chars = 0;
            dialogue = 0;
        }
        chars += cost;
        if next.is_some_and(|l| l.kind == LineKind::Dialogue) {
            dialogue += 1;
        }
    }
    out
}
