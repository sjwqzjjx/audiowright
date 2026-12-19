// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 规则预标注（设计 §3.1，确定性）：同段紧邻引号的说话标签 → 候选说话人；
//! 同段只有一个已知说话人时段内继承；两人交替时给低置信度的交替候选。
//! 结果作为 LLM 的提示输入，也用于批量改的“同模式”判断。

mod en;
mod zh;

use aw_project::Gender;
use aw_text::Lang;

use crate::{Line, LineKind};

/// 候选的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintSource {
    /// 引号前的“X说：” / `X said,`
    TagBefore,
    /// 引号后的“X说。” / `said X.`
    TagAfter,
    /// 同段其他台词有明确说话人
    ParagraphInherit,
    /// 两人交替
    Alternation,
}

/// 一句台词的规则线索。`pronoun` 是代词线索（他 / she），不当候选名。
#[derive(Debug, Clone, PartialEq)]
pub struct RuleHint {
    pub candidate: Option<String>,
    pub source: Option<HintSource>,
    pub pronoun: Option<Gender>,
    /// 规则自己的把握：显式标签 0.9、段内继承 0.7、交替 0.4。
    pub strength: f32,
}

const TAG_STRENGTH: f32 = 0.9;
const INHERIT_STRENGTH: f32 = 0.7;
const ALTERNATION_STRENGTH: f32 = 0.4;

/// 说话标签的识别结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tag {
    Name(String),
    Pronoun(Gender),
    None,
}

/// 与 `lines` 等长；旁白为 None，台词总有一个 RuleHint（可能没有候选）。
pub fn rule_hints(lines: &[Line], lang: Lang) -> Vec<Option<RuleHint>> {
    let mut hints: Vec<Option<RuleHint>> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| (l.kind == LineKind::Dialogue).then(|| tag_hint(lines, i, lang)))
        .collect();
    inherit_in_paragraph(lines, &mut hints);
    alternate(lines, &mut hints);
    hints
}

fn tag_hint(lines: &[Line], i: usize, lang: Lang) -> RuleHint {
    let para = lines[i].para;
    let neighbor = |j: Option<usize>| {
        j.and_then(|j| lines.get(j))
            .filter(|l| l.kind == LineKind::Narration && l.para == para)
    };
    let (before, after) = match lang {
        Lang::En => (
            neighbor(i.checked_sub(1)).map_or(Tag::None, |l| en::tag_before(&l.text)),
            neighbor(Some(i + 1)).map_or(Tag::None, |l| en::tag_after(&l.text)),
        ),
        _ => (
            neighbor(i.checked_sub(1)).map_or(Tag::None, |l| zh::tag_before(&l.text)),
            neighbor(Some(i + 1)).map_or(Tag::None, |l| zh::tag_after(&l.text)),
        ),
    };
    let mut hint = RuleHint {
        candidate: None,
        source: None,
        pronoun: None,
        strength: 0.0,
    };
    for (tag, source) in [
        (after, HintSource::TagAfter),
        (before, HintSource::TagBefore),
    ] {
        match tag {
            Tag::Name(n) if hint.candidate.is_none() => {
                hint.candidate = Some(n);
                hint.source = Some(source);
                hint.strength = TAG_STRENGTH;
            }
            Tag::Pronoun(g) if hint.pronoun.is_none() => hint.pronoun = Some(g),
            _ => {}
        }
    }
    hint
}

/// 同段只有一个明确候选时，段内其余没有候选的台词继承它。
fn inherit_in_paragraph(lines: &[Line], hints: &mut [Option<RuleHint>]) {
    let mut start = 0;
    while start < lines.len() {
        let para = lines[start].para;
        let end = (start..lines.len())
            .find(|&j| lines[j].para != para)
            .unwrap_or(lines.len());
        let mut names: Vec<&str> = hints[start..end]
            .iter()
            .flatten()
            .filter_map(|h| h.candidate.as_deref())
            .collect();
        names.dedup();
        if let [only] = names.as_slice() {
            let only = only.to_string();
            for h in hints[start..end].iter_mut().flatten() {
                if h.candidate.is_none() {
                    h.candidate = Some(only.clone());
                    h.source = Some(HintSource::ParagraphInherit);
                    h.strength = INHERIT_STRENGTH;
                }
            }
        }
        start = end;
    }
}

/// 自成一段、没有候选的台词：前两句台词的说话人已知且不同时，取“前前一句”的人。
fn alternate(lines: &[Line], hints: &mut [Option<RuleHint>]) {
    let mut prev: Option<(String, u32)> = None;
    let mut prev2: Option<String> = None;
    for i in 0..lines.len() {
        let Some(h) = hints[i].as_mut() else { continue };
        let para = lines[i].para;
        if h.candidate.is_none()
            && let (Some((p, p_para)), Some(p2)) = (&prev, &prev2)
            && *p_para != para
            && p != p2
        {
            h.candidate = Some(p2.clone());
            h.source = Some(HintSource::Alternation);
            h.strength = ALTERNATION_STRENGTH;
        }
        match h.candidate.clone() {
            Some(name) => {
                if let Some((p, _)) = &prev
                    && *p != name
                {
                    prev2 = Some(p.clone());
                }
                prev = Some((name, para));
            }
            None => {
                prev = None;
                prev2 = None;
            }
        }
    }
}
