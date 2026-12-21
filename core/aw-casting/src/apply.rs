// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用（设计 §3.4）与人工修正的辅助（§3.6 “本章规则候选同为 X 的台词”）。

use std::collections::HashMap;

use aw_project::{
    ApplyPlan, ApplyStats, CastingState, PlanCharacter, PlanLine, Project, ProjectError,
};

use crate::job::{acquire, job_status, project_roster};
use crate::{
    AssignContext, CastingError, LineKind, assign_voices, lines_from_segments, normalize_name,
    rule_hints,
};

/// 用户在审核面板上的决定。名字用审核列表里的 `name`。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewDecision {
    /// 不要的新角色：它们的台词说话人保持不变（只写情绪）。
    pub rejected_characters: Vec<String>,
    /// 接受的合并建议 (from, into)：from 的台词归 into，from 的名字和别名并进 into。
    pub accepted_merges: Vec<(String, String)>,
}

/// 把草稿写进项目（一个事务），然后给没有声音的角色自动分配声音。
/// 任务不在“待审核”状态时返回 `NotReviewable`；有选角任务正在运行时返回 `Busy`。
pub fn apply_review(
    project: &Project,
    decision: &ReviewDecision,
    ctx: &AssignContext<'_>,
) -> Result<ApplyStats, CastingError> {
    let _lock = acquire(project.path())?;
    match job_status(project)? {
        Some(job) if job.state == CastingState::PendingReview => {}
        _ => return Err(CastingError::NotReviewable),
    }
    let plan = build_plan(project, decision)?;
    Ok(project.apply_casting(&plan, &|c| assign_voices(c, ctx))?)
}

/// 用户同时接受了 A→B 和 B→A（或更长的环）：拒绝应用，否则这些角色都会从计划里消失。
fn reject_cycles(merged: &HashMap<String, String>) -> Result<(), ProjectError> {
    for start in merged.keys() {
        let mut n = start;
        for _ in 0..merged.len() {
            match merged.get(n) {
                Some(next) if next == start => {
                    return Err(ProjectError::Invalid(format!(
                        "合并成了环（{start} → {next} → … → {start}），请只保留一个方向"
                    )));
                }
                Some(next) => n = next,
                None => break,
            }
        }
    }
    Ok(())
}

/// Ruling：没有台词的新角色不建（第 1 步列了但第 2 步一句也没判给它）。
fn build_plan(project: &Project, decision: &ReviewDecision) -> Result<ApplyPlan, ProjectError> {
    let roster = project_roster(project)?;
    let canon = |n: &str| roster.resolve(n).map(|e| e.name.clone());
    // 合并：from → into（沿链追到底，防环）
    let mut merged: HashMap<String, String> = HashMap::new();
    for (from, into) in &decision.accepted_merges {
        if let (Some(f), Some(i)) = (canon(from), canon(into))
            && f != i
        {
            merged.insert(f, i);
        }
    }
    reject_cycles(&merged)?;
    let target = |name: String| {
        let mut n = name;
        for _ in 0..=merged.len() {
            match merged.get(&n) {
                Some(next) => n = next.clone(),
                None => break,
            }
        }
        n
    };
    let rejected: Vec<String> = decision
        .rejected_characters
        .iter()
        .filter_map(|n| canon(n))
        .collect();
    let is_new = |n: &str| roster.resolve(n).is_some_and(|e| e.existing_id.is_none());

    let mut lines = Vec::new();
    let mut used: HashMap<String, u32> = HashMap::new();
    for d in project.casting_drafts()? {
        let key = d
            .speaker_name
            .as_deref()
            .and_then(canon)
            .map(target)
            .filter(|k| !(rejected.contains(k) && is_new(k)));
        if let Some(k) = &key {
            *used.entry(k.clone()).or_default() += 1;
        }
        lines.push(PlanLine {
            segment_id: d.segment_id,
            character_key: key,
            emotion: d.emotion,
            intensity: d.intensity,
            confidence: d.confidence,
        });
    }
    let characters = roster
        .entries()
        .iter()
        .filter(|e| !merged.contains_key(&e.name))
        .filter(|e| e.existing_id.is_some() || used.contains_key(&e.name))
        .filter(|e| e.existing_id.is_some() || !crate::prompt::is_reserved_name(&e.name))
        .map(|e| {
            let mut aliases = e.aliases.clone();
            for (from, into) in &merged {
                if *into != e.name {
                    continue;
                }
                if let Some(f) = roster.resolve(from) {
                    aliases
                        .extend(std::iter::once(f.name.clone()).chain(f.aliases.iter().cloned()));
                }
            }
            aliases.retain(|a| *a != e.name);
            aliases.dedup();
            PlanCharacter {
                key: e.name.clone(),
                existing_id: e.existing_id,
                name: e.name.clone(),
                aliases,
                gender: e.gender,
                age: e.age,
                description: e.description.clone(),
            }
        })
        .collect();
    Ok(ApplyPlan { characters, lines })
}

/// (组成台词单元的句子, 规则候选名)。
type UnitCandidate = (Vec<i64>, Option<String>);

/// 一章的规则候选。
fn chapter_candidates(
    project: &Project,
    chapter_id: i64,
) -> Result<Vec<UnitCandidate>, ProjectError> {
    let lang = project.book()?.language;
    let segs = project.segments(chapter_id, 0, u32::MAX)?;
    let lines = lines_from_segments(&segs);
    let hints = rule_hints(&lines, lang);
    Ok(lines
        .into_iter()
        .zip(hints)
        .filter(|(l, _)| l.kind == LineKind::Dialogue)
        .map(|(l, h)| (l.segment_ids, h.and_then(|h| h.candidate)))
        .collect())
}

/// 这一句台词的规则候选说话人（批量改菜单“本章规则候选同为 X 的台词都改成 X”用）。
pub fn segment_rule_candidate(
    project: &Project,
    segment_id: i64,
) -> Result<Option<String>, ProjectError> {
    let seg = project.segment(segment_id)?;
    Ok(chapter_candidates(project, seg.chapter_id)?
        .into_iter()
        .find(|(ids, _)| ids.contains(&segment_id))
        .and_then(|(_, c)| c))
}

/// 本章规则候选（规范化后）等于 `candidate` 的台词句。
pub fn same_rule_pattern_segments(
    project: &Project,
    chapter_id: i64,
    candidate: &str,
) -> Result<Vec<i64>, ProjectError> {
    let want = normalize_name(candidate);
    Ok(chapter_candidates(project, chapter_id)?
        .into_iter()
        .filter(|(_, c)| c.as_deref().is_some_and(|c| normalize_name(c) == want))
        .flat_map(|(ids, _)| ids)
        .collect())
}

/// 放弃选角（清空任务与草稿）。有任务正在运行时返回 `Busy`（先取消或暂停它）。
pub fn discard_casting(project: &Project) -> Result<(), CastingError> {
    let _lock = acquire(project.path())?;
    Ok(project.discard_casting()?)
}
