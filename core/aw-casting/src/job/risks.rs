// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复核按引号单元聚合，纠正时只返回本次草稿里仍然可写的句子。

use super::worker::{ChapterText, evidence::Reader};
use super::{CastingScope, project_roster, saved_scope};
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
}

fn addresses_self(text: &str, name: &str) -> bool {
    let first = text
        .trim_start_matches(['“', '「', '『', '‘', '"', '\''])
        .split_once([',', '，', '!', '！', '？', '?', '。']);
    first.is_some_and(|(s, _)| normalize_name(s) == normalize_name(name))
}

pub fn review_risks(project: &Project) -> Result<Vec<ReviewRisk>, ProjectError> {
    let roster = project_roster(project)?;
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
        roster
            .resolve(name)
            .map_or_else(|| normalize_name(name), |e| normalize_name(&e.name))
    };
    let mut counts = HashMap::new();
    for name in drafts.values().filter_map(|d| d.speaker_name.as_deref()) {
        *counts.entry(canon(name)).or_insert(0usize) += 1;
    }
    let mut risks = Vec::new();
    let job = project.casting_job()?;
    let scope = job.as_ref().and_then(saved_scope);
    let mut reader = Reader::new(project, job.as_ref())?;
    for ch in project.chapters()? {
        if matches!(&scope,Some(CastingScope::Chapters(ids)) if !ids.contains(&ch.id))
            || matches!(&scope,Some(CastingScope::Book) if !ch.narrate)
        {
            continue;
        }
        let chapter_epoch = project.chapter_casting_epoch(ch.id)?;
        let text = ChapterText::load(project, ch.id)?;
        // 全锁章没有草稿，也须计入批序号和签名前缀。
        let mut notes = match &mut reader {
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
        let mut last = None;
        for (i, l) in lines.iter().enumerate() {
            if starts_scene(l)
                || l.segment_ids
                    .first()
                    .is_some_and(|id| text.boundaries.contains(id))
            {
                last = None;
            }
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
            let speaker = d.speaker_name.as_deref();
            let who = speaker.map(canon);
            let rule = d.rule_candidate.as_deref();
            let suggestion = rule
                .and_then(|n| roster.resolve(n))
                .map(|r| r.name.as_str());
            let previous = last.replace((l.para, who.clone(), d.batch_no));
            let locked_conflict = l
                .segment_ids
                .iter()
                .filter_map(|id| locked.get(id))
                .any(|id| {
                    id.is_none()
                        || *id
                            != speaker
                                .and_then(|n| roster.resolve(n))
                                .and_then(|e| e.existing_id)
                });
            let note = notes.remove(&ids);
            let (priority, mut reason) = match speaker {
                _ if locked_conflict => (
                    0,
                    "同一引号内与已锁定的说话人不一致，仅可调整未锁定部分".to_string(),
                ),
                None => (0, "说话人未知".to_string()),
                Some(_) if rule.is_some_and(|c| Some(canon(c)) != who) => {
                    (1, format!("与说话标签冲突 · {}", rule.unwrap_or_default()))
                }
                Some(n)
                    if addresses_self(&l.text, n)
                        || roster.resolve(n).is_some_and(|e| {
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
                _ if d.confidence < 0.8 => (4, format!("把握较低 · {:.0}%", d.confidence * 100.0)),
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
                },
            ));
        }
    }
    risks.sort_by_key(|(p, _)| *p);
    Ok(risks.into_iter().map(|(_, r)| r).collect())
}
