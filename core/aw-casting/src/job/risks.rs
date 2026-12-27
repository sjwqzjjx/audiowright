// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复核按引号单元聚合，纠正时只返回本次草稿里仍然可写的句子。

use super::worker::{ChapterText, evidence::Reader};
use super::{CastingScope, saved_scope};
use crate::dossier::cast::ReviewCast;
use crate::{LineKind, normalize_name, starts_scene};
use aw_project::{Project, ProjectError};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRisk {
    pub chapter_id: i64,
    /// 用于区分正文改动前后复用同一台词 ID 的两份审核结果。
    pub chapter_epoch: i64,
    pub chapter: String,
    pub segment_ids: Vec<i64>,
    pub text: String,
    pub before: String,
    pub after: String,
    pub speaker: Option<String>,
    pub suggestion: Option<String>,
    pub reason: String,
    /// 不看也行：不处理也不会念错人，或只影响露一两面的人。界面默认不列。
    pub minor: bool,
}

const LOW: &str = "把握较低";
/// 把握不高于这个数，判给有名有姓的常见角色时建议核对。
const SHAKY: f32 = 0.5;
/// 台词达到这么多句的才算常见角色。
const REGULAR_LINES: usize = 10;

/// 说话标签截到的词就是判定的这个人，只是多带或少带了几个字（“周主管怒”“一旁的末角”“刺客〔805-0〕”）。
fn same_person(rule: &str, speaker: &str) -> bool {
    let rule = normalize_name(rule);
    let speaker = normalize_name(crate::display_name(speaker));
    if speaker.is_empty() || rule.is_empty() {
        return false;
    }
    // 名字后面多出两个字以上的多半是另一个人（“周主管的秘书”“陈伶母亲”）
    let trailing = |(_, tail): (&str, &str)| tail.chars().count() <= 1;
    rule.rsplit_once(speaker.as_str()).is_some_and(trailing)
        || (rule.chars().count() > 1 && speaker.ends_with(&rule))
}

fn addresses_self(text: &str, name: &str) -> bool {
    let first = text
        .trim_start_matches(['“', '「', '『', '‘', '"', '\''])
        .split_once([',', '，', '!', '！', '？', '?', '。']);
    first.is_some_and(|(s, _)| normalize_name(s) == normalize_name(name))
}

/// 本章里“少年”按后文认作某人的，在真名出现之前判给他的第一句标为疑点。
struct LocalNames<'a>(Vec<(&'a str, &'a str, bool)>);

impl<'a> LocalNames<'a> {
    fn new(locals: &'a [(String, String)]) -> Self {
        Self(
            locals
                .iter()
                .map(|(word, name)| (word.as_str(), name.as_str(), false))
                .collect(),
        )
    }

    fn read(&mut self, text: &str) {
        for (_, name, settled) in &mut self.0 {
            *settled |= text.contains(*name);
        }
    }

    fn doubt(&mut self, speaker: &str) -> Option<&'a str> {
        let (word, _, settled) = self
            .0
            .iter_mut()
            .find(|(_, name, settled)| *name == speaker && !settled)?;
        *settled = true;
        Some(word)
    }
}

pub fn review_risks(project: &Project) -> Result<Vec<ReviewRisk>, ProjectError> {
    let cast = ReviewCast::load(project)?;
    let drafts: HashMap<_, _> = project
        .casting_drafts()?
        .into_iter()
        .map(|d| (d.segment_id, d))
        .collect();
    if drafts.is_empty() {
        return Ok(Vec::new());
    }
    // 后续批可能把名字并成某个角色的别名：比较、计数一律按归一后的角色名。
    let canon = |name: &str| {
        cast.resolve(name)
            .map_or_else(|| normalize_name(name), |e| normalize_name(&e.name))
    };
    let mut counts = HashMap::new();
    // 展示和比较都用这个人现在的名字
    let now = |d: &aw_project::DraftLine| {
        cast.speaker(d)
            .map(|e| e.name.clone())
            .or_else(|| d.speaker_name.clone())
    };
    for name in drafts.values().filter_map(now) {
        *counts.entry(canon(&name)).or_insert(0usize) += 1;
    }
    let mut risks = Vec::new();
    let job = project.casting_job()?;
    let scope = job.as_ref().and_then(saved_scope);
    let reader = Reader::new(project, job.as_ref())?;
    for ch in project.chapters()? {
        if matches!(&scope,Some(CastingScope::Chapters(ids)) if !ids.contains(&ch.id))
            || matches!(&scope,Some(CastingScope::Book) if !ch.narrate)
        {
            continue;
        }
        let chapter_epoch = project.chapter_casting_epoch(ch.id)?;
        let text = ChapterText::load(project, ch.id)?;
        // 全锁章没有草稿，也须计入批序号和签名前缀。
        let mut notes = match &reader {
            Some(reader) => reader.chapter(project, &text, chapter_epoch, &drafts)?,
            None => HashMap::new(),
        };
        let locked: HashMap<_, _> = text
            .segs
            .iter()
            .filter(|s| s.speaker_locked)
            .map(|s| (s.id, s.character_id))
            .collect();
        let lines = &text.lines;
        let mut local = LocalNames::new(cast.locals_in(ch.id));
        let mut last = None;
        for (i, l) in lines.iter().enumerate() {
            if starts_scene(l)
                || l.segment_ids
                    .first()
                    .is_some_and(|id| text.boundaries.contains(id))
            {
                last = None;
            }
            local.read(&l.text);
            if l.kind != LineKind::Dialogue {
                continue;
            }
            let ids: Vec<_> = l
                .segment_ids
                .iter()
                .copied()
                .filter(|id| drafts.contains_key(id))
                .collect();
            let Some(d) = ids.first().and_then(|id| drafts.get(id)) else {
                last = None;
                continue;
            };
            let speaker = now(d);
            let speaker = speaker.as_deref();
            let who = speaker.map(canon);
            let rule = d.rule_candidate.as_deref();
            let suggestion = rule.and_then(|n| cast.resolve(n)).map(|r| r.name.as_str());
            let previous = last.replace((l.para, who.clone(), d.batch_no));
            let locked_conflict = l
                .segment_ids
                .iter()
                .filter_map(|id| locked.get(id))
                .any(|id| {
                    id.is_none()
                        || *id
                            != speaker
                                .and_then(|n| cast.resolve(n))
                                .and_then(|e| e.existing_id)
                });
            let note = notes.remove(&ids);
            let (priority, mut reason) = match speaker {
                _ if locked_conflict => (
                    0,
                    "同一引号内与已锁定的说话人不一致，仅可调整未锁定部分".to_string(),
                ),
                None => (0, "说话人未知".to_string()),
                Some(n) if rule.is_some_and(|c| Some(canon(c)) != who && !same_person(c, n)) => {
                    (1, format!("与说话标签冲突 · {}", rule.unwrap_or_default()))
                }
                Some(n)
                    if addresses_self(&l.text, n)
                        || cast.resolve(n).is_some_and(|e| {
                            e.aliases.iter().any(|a| addresses_self(&l.text, a))
                        }) =>
                {
                    (2, "台词开头称呼了自己".into())
                }
                Some(_)
                    if previous.as_ref().is_some_and(|(p, prev, b)| {
                        *p == l.para && prev.is_some() && *prev != who && *b != d.batch_no
                    }) =>
                {
                    (3, "批次边界同段换人".into())
                }
                Some(_)
                    if previous.as_ref().is_some_and(|(p, prev, _)| {
                        *p == l.para && prev.is_some() && *prev != who
                    }) && rule.is_none() =>
                {
                    (3, "同段换人，缺少说话标签".into())
                }
                Some(n) if let Some(word) = local.doubt(n) => (
                    4,
                    format!(
                        "按后文把本章的“{word}”认作{}，请核对",
                        crate::display_name(n)
                    ),
                ),
                _ if d.confidence < 0.8 => (4, format!("{LOW} · {:.0}%", d.confidence * 100.0)),
                Some(_)
                    if who.as_ref().and_then(|w| counts.get(w)) == Some(&ids.len())
                        && rule.is_none() =>
                {
                    (5, "只出现一次，缺少说话标签".into())
                }
                // 已消除的冲突仍可供人查看，排在待处理风险之后。
                _ if note.is_some() => (6, String::new()),
                _ => continue,
            };
            let lines_of = who.as_ref().and_then(|w| counts.get(w)).copied();
            let regular = lines_of.unwrap_or_default() >= REGULAR_LINES;
            let minor = match priority {
                0 if locked_conflict => false,
                // 路人插话、省略号、加引号的词：应用后不改动说话人。标签写明是谁的才值得看
                0 => suggestion.is_none(),
                // 标签截到的不是名单里的人，多半是截错了字
                1 => suggestion.is_none(),
                2 => false,
                3 => !regular,
                4 => !regular || (reason.starts_with(LOW) && d.confidence > SHAKY),
                _ => true,
            };
            if let Some(note) = note {
                if !reason.is_empty() {
                    reason.push_str(" · ");
                }
                reason.push_str(&note);
            }
            let context = |part: &[crate::Line]| {
                part.iter()
                    .map(|l| l.text.chars().take(120).collect::<String>())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            risks.push((
                priority,
                ReviewRisk {
                    chapter_id: ch.id,
                    chapter_epoch,
                    chapter: ch.display_title.clone(),
                    segment_ids: ids,
                    text: l.text.chars().take(320).collect(),
                    before: context(&lines[i.saturating_sub(2)..i]),
                    after: context(&lines[i + 1..(i + 3).min(lines.len())]),
                    speaker: speaker.map(str::to_owned),
                    suggestion: suggestion
                        .filter(|n| Some(*n) != speaker)
                        .map(str::to_owned),
                    reason,
                    minor,
                },
            ));
        }
    }
    risks.sort_by_key(|(p, r)| (r.minor, *p));
    Ok(risks.into_iter().map(|(_, r)| r).collect())
}

#[cfg(test)]
mod tests {
    use super::same_person;

    #[test]
    fn a_longer_name_after_the_label_is_someone_else() {
        for (rule, speaker) in [
            ("周主管怒", "周主管"),
            ("一旁的末角", "末角"),
            ("刺客", "刺客〔805-0〕"),
            ("主管", "周主管"),
        ] {
            assert!(same_person(rule, speaker), "{rule} / {speaker}");
        }
        for (rule, speaker) in [
            ("周主管的秘书", "周主管"),
            ("陈伶母亲", "陈伶"),
            ("陈伶", "陈伶母亲"),
            ("", "陈伶"),
        ] {
            assert!(!same_person(rule, speaker), "{rule} / {speaker}");
        }
    }
}
