// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use super::{AssignmentVoice, Plans, compare_assignments};
use aw_project::{Project, ProjectError, SegmentInfo, SegmentKind, VoiceCandidate};
use aw_text::Lang;
use std::collections::{HashMap, HashSet, VecDeque};

type Counts = HashMap<(i64, i64), (u32, u32)>;

/// 与应用选角时的关系窗口一致。只在本章最近 24 句、8 轮中统计，每轮每人最多一次。
fn count_chapter(
    counts: &mut Counts,
    roles: &HashSet<i64>,
    segments: &[SegmentInfo],
    boundaries: &HashSet<i64>,
) {
    let mut recent = VecDeque::<(u32, i64)>::new();
    let mut narration = String::new();
    let mut paragraph = None;
    let mut seen = Vec::with_capacity(8);
    for s in segments {
        if boundaries.contains(&s.id) {
            recent.clear();
            narration.clear();
            paragraph = None;
        }
        if s.kind == SegmentKind::Pause {
            continue;
        }
        if paragraph.is_some()
            && (paragraph != Some(s.para_idx) || s.kind != SegmentKind::Narration)
        {
            if aw_text::is_scene_break(&narration) {
                recent.clear();
            }
            narration.clear();
            paragraph = None;
        }
        if s.kind == SegmentKind::Narration {
            if !recent.is_empty() {
                if paragraph.is_some() && s.lang == Lang::En {
                    narration.push(' ');
                }
                narration.push_str(s.text_raw.trim());
                paragraph = Some(s.para_idx);
            }
            continue;
        }
        let Some(id) = s.character_id.filter(|id| {
            s.kind == SegmentKind::Dialogue && s.voice_override.is_none() && roles.contains(id)
        }) else {
            recent.clear();
            continue;
        };
        while recent.front().is_some_and(|&(idx, _)| s.idx - idx > 24) {
            recent.pop_front();
        }
        if let Some((at, last)) = recent.back_mut()
            && *last == id
        {
            *at = s.idx;
            continue;
        }
        seen.clear();
        for (i, &(idx, other)) in recent.iter().rev().enumerate() {
            if id == other || seen.contains(&other) {
                continue;
            }
            seen.push(other);
            let (turns, scenes) = counts.entry((id.min(other), id.max(other))).or_default();
            if i == 0 && s.idx - idx <= 3 {
                *turns += 1;
            }
            *scenes += 1;
        }
        if recent.len() == 8 {
            recent.pop_front();
        }
        recent.push_back((s.idx, id));
    }
}

/// `fallback` 是渲染器的兜底声音：书和旁白角色都没设声音时旁白实际用它，不能再分给角色。
/// 先在同一读事务取得全书关系，再释放快照做两次试配。内存中只保留一章正文。
pub fn book_assignments(
    book: &Project,
    available: &[AssignmentVoice],
    local_only: bool,
    reconsider: &HashSet<i64>,
    fallback: Option<&str>,
) -> Result<Plans, ProjectError> {
    let (roles, lang, narrator, counts) = book.read_export_snapshot(|_| {
        let set = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
        let characters = book.characters()?;
        let narrator = set(book.default_voice_id()?)
            .or_else(|| {
                characters
                    .iter()
                    .find(|c| c.is_narrator)
                    .and_then(|c| set(c.voice_id.clone()))
            })
            .or_else(|| set(fallback.map(str::to_owned)));
        let roles: Vec<_> = characters
            .into_iter()
            .filter(|c| !c.is_narrator)
            .map(|c| VoiceCandidate {
                id: c.id,
                name: c.name,
                gender: c.gender,
                age: c.age,
                line_count: c.line_count,
                voice_id: if reconsider.contains(&c.id) {
                    None
                } else {
                    c.voice_id
                },
            })
            .collect();
        let ids = roles.iter().map(|r| r.id).collect();
        let mut counts = Counts::new();
        if roles.len() > 1 {
            for ch in book.chapters()? {
                count_chapter(
                    &mut counts,
                    &ids,
                    &book.segments(ch.id, 0, u32::MAX)?,
                    &book.scene_boundaries(ch.id)?.into_iter().collect(),
                );
            }
        }
        Ok::<_, ProjectError>((roles, book.book()?.language, narrator, counts))
    })?;
    let relations: Vec<_> = counts
        .into_iter()
        .map(|((a, b), (t, s))| (a, b, t, s))
        .collect();
    Ok(compare_assignments(
        &roles,
        available,
        lang,
        narrator.as_deref(),
        local_only,
        &relations,
    ))
}
