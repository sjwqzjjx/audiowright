// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 规则预标注（设计 §3.1，确定性）：同段紧邻引号的说话标签 → 候选说话人；
//! 同段只有一个已知说话人时段内继承。不做两人交替推断：评测里几乎全错，模型又会照抄提示，
//! 轮流说话交给 LLM（提示词里有说明）。
//! 结果作为 LLM 的提示输入，也用于批量改的“同模式”判断。

mod en;
mod zh;
mod zh_words;

pub(crate) use zh_words::only_manner;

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
}

/// 一句台词的规则线索。`pronoun` 是代词线索（他 / she），不当候选名。
#[derive(Debug, Clone, PartialEq)]
pub struct RuleHint {
    pub candidate: Option<String>,
    pub source: Option<HintSource>,
    pub pronoun: Option<Gender>,
    /// 规则自己的把握：显式标签 0.9、段内继承 0.7。
    pub strength: f32,
}

pub(crate) const TAG_STRENGTH: f32 = 0.9;
const INHERIT_STRENGTH: f32 = 0.7;

/// 说话标签的识别结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tag {
    Name(String),
    Pronoun(Gender),
    /// 描述性主语（`the nephew`、`Scrooge's nephew`）：有人在说话，但给不出名字，不当候选。
    Described,
    None,
}

/// 与 `lines` 等长；旁白为 None，台词总有一个 RuleHint（可能没有候选）。
pub fn rule_hints(lines: &[Line], lang: Lang) -> Vec<Option<RuleHint>> {
    rule_hints_with_boundaries(lines, lang, &[])
}

pub(crate) fn rule_hints_with_boundaries(
    lines: &[Line],
    lang: Lang,
    boundaries: &[i64],
) -> Vec<Option<RuleHint>> {
    let mut out = Vec::with_capacity(lines.len());
    for scene in crate::batch::scene_ranges(lines, boundaries) {
        let part = &lines[scene];
        let mut start = 0;
        while start < part.len() {
            let end = (start + 1..part.len())
                .find(|&i| part[i].para != part[start].para)
                .unwrap_or(part.len());
            paragraph(&part[start..end], lang, &mut out);
            start = end;
        }
    }
    out
}

pub(crate) fn addresses(text: &str, name: &str) -> bool {
    let first = opening(text);
    !first.is_empty() && crate::normalize_name(first) == crate::normalize_name(name)
}

/// 台词开头到第一个标点为止的几个字，可能是在叫人（“大师兄！！”）。
pub(crate) fn opening(text: &str) -> &str {
    let bare = text
        .trim_start()
        .trim_start_matches(['“', '「', '『', '‘', '"', '\''])
        .trim();
    let first = bare
        .split([',', '，', '!', '！', '?', '？', '。', '”', '」', '"'])
        .next()
        .unwrap_or("");
    first.trim().strip_prefix("My dear ").unwrap_or(first)
}

pub(crate) fn cast_change(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "走进",
        "走進",
        "走来",
        "走來",
        "推门",
        "推門",
        "插話",
        "闯入",
        "闖入",
        "突然",
        "陌生",
        "插话",
        "进来",
        "進來",
        "挤了",
        "有人",
        "离开",
        "離開",
        "退下",
        "走出",
        "走了出去",
        "出场",
        "離場",
        "只剩",
        "打断",
        "打斷",
        "传来",
        "傳來",
        "entered",
        "stranger",
        "arrived",
        "interrupted",
        "came in",
        "cut in",
        "went out",
        "walked out",
        "left the",
        "departed",
        "exited",
    ]
    .iter()
    .any(|s| text.contains(s))
}

pub(crate) fn pick(text: &str, lang: Lang, after: bool) -> Tag {
    let zh = || {
        if after {
            zh::tag_after(text)
        } else {
            zh::tag_before(text)
        }
    };
    let en = || {
        if after {
            en::tag_after(text)
        } else {
            en::tag_before(text)
        }
    };
    match lang {
        Lang::En => match en() {
            Tag::None => zh(),
            t => t,
        },
        _ => match zh() {
            Tag::None => en(),
            t => t,
        },
    }
}

fn paragraph(lines: &[Line], lang: Lang, out: &mut Vec<Option<RuleHint>>) {
    let offset = out.len();
    let mut block = false;
    for (i, line) in lines.iter().enumerate() {
        if line.kind == LineKind::Narration {
            block |=
                cast_change(&line.text) || (i > 0 && line.text.trim_end().ends_with(['：', ':']));
            out.push(None);
            continue;
        }
        let mut hint = RuleHint {
            candidate: None,
            source: None,
            pronoun: None,
            strength: 0.0,
        };
        let after = lines
            .get(i + 1)
            .filter(|l| l.kind == LineKind::Narration)
            .filter(|l| !l.text.trim_end().ends_with(['：', ':']));
        let before = i
            .checked_sub(1)
            .and_then(|j| lines.get(j))
            .filter(|l| l.kind == LineKind::Narration);
        let tag = |n: Option<&Line>, after| n.map_or(Tag::None, |n| pick(&n.text, lang, after));
        let mut tags = [
            (tag(after, true), HintSource::TagAfter),
            (tag(before, false), HintSource::TagBefore),
        ];
        // “张三问：‘……’李四笑道，‘……’”：后一个标签引向下一句，不是这句的
        let leads_on = after.is_some_and(|n| n.text.trim_end().ends_with(['，', ',']))
            && lines
                .get(i + 2)
                .is_some_and(|l| l.kind == LineKind::Dialogue);
        if leads_on && tags[1].0 != Tag::None {
            tags.reverse();
        }
        let disputed = matches!((&tags[0].0, &tags[1].0), (Tag::Name(a), Tag::Name(b)) if a != b)
            && !before.is_some_and(|n| n.text.trim_end().ends_with(['：', ':']));
        for (tag, source) in tags {
            match tag {
                Tag::Name(name)
                    if !addresses(&line.text, &name) && !crate::roster::is_contextual(&name) =>
                {
                    hint.candidate = Some(name);
                    hint.source = Some(source);
                    hint.strength = if disputed {
                        INHERIT_STRENGTH
                    } else {
                        TAG_STRENGTH
                    };
                    break;
                }
                Tag::Pronoun(g) => {
                    hint.pronoun = Some(g);
                    block = true;
                    break;
                }
                Tag::Name(_) | Tag::Described => {
                    block = true;
                    break;
                }
                Tag::None => {}
            }
        }
        out.push(Some(hint));
    }
    if block {
        return;
    }
    let hints = &mut out[offset..];
    let mut names = hints.iter().flatten().filter_map(|h| h.candidate.as_ref());
    let Some(name) = names.next().cloned() else {
        return;
    };
    if names.any(|other| *other != name) {
        return;
    }
    for (line, hint) in lines.iter().zip(hints) {
        if let Some(h) = hint
            && h.candidate.is_none()
            && !addresses(&line.text, &name)
        {
            h.candidate = Some(name.clone());
            h.source = Some(HintSource::ParagraphInherit);
            h.strength = INHERIT_STRENGTH;
        }
    }
}
