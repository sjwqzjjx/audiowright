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

const INPUT_CHARS: usize = 8000;
const CONTEXT_CHARS: usize = 2000;
// 与逐句请求的 200 + 60 × 台词数对应，配置放大时仍给输出留够空间。
const OUTPUT_TOKENS: usize = 2600;

pub fn make_batches(
    chapter_id: i64,
    lines: &[Line],
    max_dialogue: usize,
    context: usize,
) -> Vec<Batch> {
    make_batches_with_boundaries(chapter_id, lines, max_dialogue, context, &[])
}

/// 规则继承、后文与分批共用同一组场界。人工场景从指定句开始。
pub(crate) fn scene_ranges(
    lines: &[Line],
    boundaries: &[i64],
) -> impl Iterator<Item = std::ops::Range<usize>> {
    let manual: std::collections::HashSet<_> = boundaries.iter().copied().collect();
    let mut start = 0;
    (1..=lines.len()).filter_map(move |end| {
        let split = lines.get(end).is_none_or(|line| {
            starts_scene(line) || line.segment_ids.iter().any(|id| manual.contains(id))
        });
        split.then(|| std::mem::replace(&mut start, end)..end)
    })
}

pub(crate) fn make_batches_with_boundaries(
    chapter_id: i64,
    lines: &[Line],
    max_dialogue: usize,
    context: usize,
    boundaries: &[i64],
) -> Vec<Batch> {
    let max = max_dialogue.clamp(1, (OUTPUT_TOKENS - 200) / 60);
    let mut out = Vec::new();
    for scene in scene_ranges(lines, boundaries) {
        // 前缀和按实际摘录计费。台词连同紧随的第一行旁白是不可分的最小单元。
        let mut costs = vec![0usize];
        let mut turns = Vec::new();
        for i in scene.clone() {
            let line = &lines[i];
            if line.kind == LineKind::Dialogue {
                turns.push(i);
            }
            let n = line.text.chars().count();
            let len = if line.kind == LineKind::Narration && n > 1200 {
                1205
            } else {
                n
            };
            costs.push(costs.last().unwrap() + len);
        }
        let cost = |i: usize, j: usize| costs[j - scene.start] - costs[i - scene.start];
        let end_of = |turn: usize| {
            let after = turns[turn] + 1;
            // 若旁白与下一句同段，且和上一句分段，则随下一句发出，前文预算为零时也不丢标签。
            let leads_next = context == 0
                && after + 1 < scene.end
                && lines[after + 1].kind == LineKind::Dialogue
                && lines[after].para == lines[after + 1].para
                && lines[after].para != lines[after - 1].para;
            after
                + usize::from(
                    after < scene.end && lines[after].kind == LineKind::Narration && !leads_next,
                )
        };
        let mut start = scene.start;
        let mut first = 0;
        while first < turns.len() {
            // 长旁白间隙可舍弃中部，至少保留紧贴首句的一行入场动作或说话标签。
            while start + 1 < turns[first] && cost(start, end_of(first)) > INPUT_CHARS {
                start += 1;
            }
            let mut last = first;
            while last + 1 < turns.len()
                && last + 1 - first < max
                && cost(start, end_of(last + 1)) <= INPUT_CHARS
            {
                last += 1;
            }
            // 先尝试整段装入（包括短尾批）。只有装不下时才回退到最近段首。
            if last + 1 < turns.len()
                && lines[turns[last]].para == lines[turns[last + 1]].para
                && let Some(split) = (first + 1..=last)
                    .rev()
                    .find(|&i| lines[turns[i - 1]].para != lines[turns[i]].para)
                && split - first >= (last + 1 - first).div_ceil(2)
            {
                last = split - 1;
            }
            let mut end = end_of(last);
            let next = turns.get(last + 1).copied().unwrap_or(scene.end);
            // 留下后置标签；多行间隙的最后一行优先交给下一句。
            let limit = if next < scene.end {
                next.saturating_sub(1)
            } else {
                next
            };
            while end < limit && cost(start, end + 1) <= INPUT_CHARS {
                end += 1;
            }
            let mut before = start;
            while before > scene.start
                && start - before < context
                && cost(before - 1, start) <= CONTEXT_CHARS
            {
                before -= 1;
            }
            out.push(Batch {
                chapter_id,
                no: out.len() as u32,
                start,
                context: lines[before..start].iter().map(excerpt).collect(),
                lines: lines[start..end].iter().map(excerpt).collect(),
            });
            first = last + 1;
            start = end;
        }
    }
    out
}

impl Batch {
    /// 只读后文不占台词编号，也不参加前批说话人推断。只取同场、未明确归属的尾句附近。
    pub fn following_prompt(
        &self,
        lines: &[Line],
        boundaries: &[i64],
        lang: aw_text::Lang,
    ) -> String {
        let Some(i) = self
            .lines
            .iter()
            .rposition(|l| l.kind == LineKind::Dialogue)
        else {
            return String::new();
        };
        let end = self.start + self.lines.len();
        let Some(rest) = lines.get(end..) else {
            return String::new();
        };
        let hints = crate::rule_hints(&self.lines, lang);
        if hints[i].as_ref().is_some_and(|h| h.strength >= 0.9) {
            return String::new();
        }
        let mut rows = Vec::new();
        for line in rest.iter().take(4) {
            if starts_scene(line) || line.segment_ids.iter().any(|id| boundaries.contains(id)) {
                break;
            }
            let text: String = line.text.chars().take(240).collect();
            rows.push(serde_json::json!({"para":line.para, "text":text}));
        }
        if rows.is_empty() {
            return String::new();
        }
        let label = if lang == aw_text::Lang::En {
            "Following context only, do not cast"
        } else {
            "后文仅供参考，不参与选角"
        };
        format!("\n[{label}]\n{}", serde_json::Value::Array(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::rule_hints_with_boundaries;
    use aw_text::Lang;

    #[test]
    fn manual_boundary_resets_inheritance_prior_and_following() {
        let lines: Vec<_> = ["林舟说：", "“先走。”", "“慢着。”", "“还有事？”"]
            .into_iter()
            .enumerate()
            .map(|(i, text)| Line {
                text: text.into(),
                para: 1,
                segment_ids: vec![i as i64 + 1],
                note: None,
                kind: if i == 0 {
                    LineKind::Narration
                } else {
                    LineKind::Dialogue
                },
            })
            .collect();
        let b = make_batches_with_boundaries(1, &lines, 40, 10, &[3]);
        assert_eq!(b.len(), 2);
        assert_eq!(b[1].start, 2);
        assert!(b[1].context.is_empty());
        let hints = rule_hints_with_boundaries(&lines, Lang::Zh, &[3]);
        assert_eq!(
            hints[1].as_ref().unwrap().candidate.as_deref(),
            Some("林舟")
        );
        assert_eq!(hints[2].as_ref().unwrap().candidate, None);
        assert!(b[0].following_prompt(&lines, &[3], Lang::Zh).is_empty());
        let b = make_batches_with_boundaries(1, &lines, 2, 10, &[4]);
        assert!(b[0].following_prompt(&lines, &[4], Lang::Zh).is_empty());
        assert!(
            b[0].following_prompt(&lines, &[], Lang::Zh)
                .contains("还有事")
        );
    }
}
