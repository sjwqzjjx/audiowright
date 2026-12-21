// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 活跃人物由当前原文和相邻上下文重新推导，场景切换及换章不沿用旧推测。

use crate::{Batch, LineKind, Roster, RosterEntry, RuleHint, normalize_name};
use aw_text::Lang;
use std::collections::HashSet;

const ACTIVE_LIMIT: usize = 16;

pub(crate) fn candidates<'a>(
    roster: &'a Roster,
    batch: &Batch,
    hints: &[Option<RuleHint>],
) -> Vec<&'a RosterEntry> {
    let mentioned: HashSet<_> = hints
        .iter()
        .flatten()
        .filter_map(|h| h.candidate.as_deref())
        .filter_map(|name| roster.resolve(name))
        .map(|e| &e.name)
        .collect();
    let body = batch
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    let before = batch
        .context
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    let recent: HashSet<_> = roster
        .previous
        .iter()
        .filter(|(id, _)| batch.context.iter().any(|l| l.segment_ids.contains(id)))
        .map(|(_, name)| name)
        .collect();
    let mut entries: Vec<_> = roster
        .entries()
        .iter()
        .map(|e| {
            let in_text = |s: &str| {
                std::iter::once(&e.name)
                    .chain(&e.aliases)
                    .any(|name| !name.is_empty() && s.contains(&name.to_lowercase()))
            };
            let score = if mentioned.contains(&e.name) {
                5
            } else if recent.contains(&e.name) {
                4
            } else if in_text(&body) {
                3
            } else if in_text(&before) {
                2
            } else if e.existing_id.is_some() {
                1
            } else {
                0
            };
            (score, e)
        })
        .collect();
    entries.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    // 人物密集处保留全部显式命中者，平常只传小名单。
    entries
        .into_iter()
        .enumerate()
        .take_while(|(i, (score, _))| *i < ACTIVE_LIMIT || *score >= 3)
        .take(crate::MAX_KNOWN_CHARACTERS)
        .map(|(_, (_, e))| e)
        .collect()
}

/// 只有同场前文里确有两名可信说话人，且无未见标签或入场迹象时，才能省去角色发现。
pub(crate) fn prepare(
    roster: &Roster,
    batch: &mut Batch,
    hints: &[Option<RuleHint>],
    lang: Lang,
) -> bool {
    let mut seen = HashSet::new();
    for l in &mut batch.context {
        if l.kind != LineKind::Dialogue {
            continue;
        }
        if let Some((_, speaker)) = roster
            .previous
            .iter()
            .find(|(id, _)| l.segment_ids.contains(id))
        {
            seen.insert(speaker);
            let note = if lang == Lang::En {
                "previous estimate"
            } else {
                "前批推测"
            };
            l.text = format!("[{note} {speaker}] {}", l.text);
        }
    }
    if seen.len() < 2
        || hints
            .iter()
            .flatten()
            .filter_map(|h| h.candidate.as_ref())
            .any(|n| roster.resolve(n).is_none())
    {
        return false;
    }
    // 上批末尾的动作也可能引出本批第一句。
    !batch
        .context
        .iter()
        .rev()
        .take_while(|l| l.kind == LineKind::Narration)
        .chain(&batch.lines)
        .filter(|l| l.kind == LineKind::Narration)
        .any(|l| {
            let text = l.text.to_lowercase();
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
                "entered",
                "stranger",
                "arrived",
                "interrupted",
                "came in",
            ]
            .iter()
            .any(|word| text.contains(word))
        })
}

pub(crate) fn conflict(roster: &Roster, speaker: &str, hint: &Option<RuleHint>) -> bool {
    hint.as_ref()
        .and_then(|h| h.candidate.as_deref())
        .is_some_and(|name| {
            let candidate = roster.resolve(name).map_or(name, |e| &e.name);
            normalize_name(candidate) != normalize_name(speaker)
        })
}
