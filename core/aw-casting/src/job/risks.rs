// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复核按引号单元聚合，纠正时只返回本次草稿里仍然可写的句子。

use super::{CastingScope, project_roster, saved_scope};
use crate::{LineKind, lines_from_segments, normalize_name, starts_scene};
use aw_project::{Project, ProjectError};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRisk {
    pub chapter_id: i64,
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
    let mut counts = HashMap::new();
    for name in drafts.values().filter_map(|d| d.speaker_name.as_deref()) {
        *counts.entry(name).or_insert(0usize) += 1;
    }
    let mut risks = Vec::new();
    let scope = project.casting_job()?.as_ref().and_then(saved_scope);
    for ch in project.chapters()? {
        if matches!(&scope,Some(CastingScope::Chapters(ids)) if !ids.contains(&ch.id))
            || matches!(&scope,Some(CastingScope::Book) if !ch.narrate)
        {
            continue;
        }
        let segs = project.segments(ch.id, 0, u32::MAX)?;
        if !segs.iter().any(|s| drafts.contains_key(&s.id)) {
            continue;
        }
        let locked: HashMap<_, _> = segs
            .iter()
            .filter(|s| s.speaker_locked)
            .map(|s| (s.id, s.character_id))
            .collect();
        let lines = lines_from_segments(&segs);
        let mut last = None;
        for (i, l) in lines.iter().enumerate() {
            if starts_scene(l) {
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
            let rule = d.rule_candidate.as_deref();
            let suggestion = rule
                .and_then(|n| roster.resolve(n))
                .map(|r| r.name.as_str());
            let previous = last.replace((l.para, speaker, d.batch_no));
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
            let risk = match speaker {
                _ if locked_conflict => (
                    0,
                    "同一引号内与已锁定的说话人不一致，仅可调整未锁定部分".to_string(),
                ),
                None => (0, "说话人未知".to_string()),
                Some(n)
                    if rule.is_some_and(|c| {
                        normalize_name(suggestion.unwrap_or(c)) != normalize_name(n)
                    }) =>
                {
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
                Some(n)
                    if previous.is_some_and(|(p, prev, b)| {
                        p == l.para && prev.is_some_and(|s| s != n) && b != d.batch_no
                    }) =>
                {
                    (3, "批次边界同段换人".into())
                }
                Some(n)
                    if previous.is_some_and(|(p, prev, _)| {
                        p == l.para && prev.is_some_and(|s| s != n)
                    }) && rule.is_none() =>
                {
                    (3, "同段换人，缺少说话标签".into())
                }
                _ if d.confidence < 0.8 => (4, format!("把握较低 · {:.0}%", d.confidence * 100.0)),
                Some(n) if counts.get(n) == Some(&ids.len()) && rule.is_none() => {
                    (5, "只出现一次，缺少说话标签".into())
                }
                _ => continue,
            };
            let context = |part: &[crate::Line]| {
                part.iter()
                    .map(|l| l.text.chars().take(120).collect::<String>())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            risks.push((
                risk.0,
                ReviewRisk {
                    chapter_id: ch.id,
                    chapter: ch.display_title.clone(),
                    segment_ids: ids,
                    text: l.text.chars().take(320).collect(),
                    before: context(&lines[i.saturating_sub(2)..i]),
                    after: context(&lines[i + 1..(i + 3).min(lines.len())]),
                    speaker: speaker.map(str::to_owned),
                    suggestion: suggestion
                        .filter(|n| Some(*n) != speaker)
                        .map(str::to_owned),
                    reason: risk.1,
                },
            ));
        }
    }
    risks.sort_by_key(|(p, _)| *p);
    Ok(risks.into_iter().map(|(_, r)| r).collect())
}
