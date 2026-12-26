// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用（设计 §3.4）与人工修正的辅助（§3.6 “本章规则候选同为 X 的台词”）。

use std::collections::{HashMap, HashSet};

use aw_project::{
    AgeGroup, ApplyPlan, ApplyStats, CastingState, Gender, PersonSource, PlanCharacter, PlanLine,
    Project, ProjectError,
};

use crate::dossier::{cast::ReviewCast, sync::sync};
use crate::job::{acquire, job_status};
use crate::{
    AssignContext, CastingError, LineKind, assign_voices_with_relations, lines_from_segments,
    normalize_name, rule_hints,
};

/// 用户在审核面板上的决定。名字用审核列表里的 `name`。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewDecision {
    /// 不要的新角色：保留原说话人和情绪，置信度清零以便复核。
    pub rejected_characters: Vec<String>,
    /// 接受的合并建议 (from, into)：from 的台词归 into，from 的名字和别名并进 into。
    pub accepted_merges: Vec<(String, String)>,
    /// 用户在审核时自己加的角色。只有纠正用到的才会建。
    pub added_characters: Vec<NewCharacter>,
}

/// 审核时用户自己加的角色（例如给系统提示音用的“系统”）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCharacter {
    pub name: String,
    pub gender: Gender,
    pub age: AgeGroup,
}

const MAX_NEW_NAME_CHARS: usize = 30;

/// 核对用户自己取的角色名，返回去掉首尾空白的名字。不能为空、是保留名，或与已有角色、
/// 审核列表里的角色（含别名）重名，否则纠正的去向会有歧义。
pub fn check_new_character(project: &Project, name: &str) -> Result<String, ProjectError> {
    let narrators: Vec<String> = project
        .characters()?
        .into_iter()
        .filter(|c| c.is_narrator)
        .map(|c| c.name)
        .collect();
    check_new_name(&ReviewCast::load(project)?.roster, &narrators, name)
}

fn check_new_name(
    roster: &crate::Roster,
    narrators: &[String],
    name: &str,
) -> Result<String, ProjectError> {
    let name = check_name_text(narrators, name)?;
    let taken = roster
        .entries()
        .iter()
        .find(|e| goes_by(&e.name, &e.aliases, name));
    match taken {
        Some(e) => Err(ProjectError::Invalid(format!(
            "已经有“{}”这个角色，请直接选择或换个名字",
            crate::display_name(&e.name)
        ))),
        None => Ok(name.to_owned()),
    }
}

/// 名字或任一别名就是 `name`。
pub(crate) fn goes_by(own: &String, aliases: &[String], name: &str) -> bool {
    let key = normalize_name(name);
    std::iter::once(own)
        .chain(aliases)
        .any(|n| normalize_name(crate::display_name(n)) == key)
}

/// 只核对名字本身，不看有没有重名。返回去掉首尾空白的名字。
pub(crate) fn check_name_text<'a>(
    narrators: &[String],
    name: &'a str,
) -> Result<&'a str, ProjectError> {
    let name = name.trim();
    let key = normalize_name(name);
    let invalid = |message: String| Err(ProjectError::Invalid(message));
    if key.is_empty() {
        return invalid("角色名不能为空".into());
    }
    if name.chars().count() > MAX_NEW_NAME_CHARS {
        return invalid(format!("角色名最多 {MAX_NEW_NAME_CHARS} 个字"));
    }
    if name.contains(['〔', '〕']) || name.chars().any(char::is_control) {
        return invalid("角色名里有不能用的符号".into());
    }
    if crate::prompt::is_reserved_name(name) || narrators.iter().any(|n| normalize_name(n) == key) {
        return invalid(format!("“{name}”是保留的名字，请换一个"));
    }
    Ok(name)
}

/// 改名的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameOutcome {
    Renamed,
    /// 新名字已经是另一个角色的名字或别名，什么都没改；界面可以问用户要不要合并。
    Taken {
        character_id: i64,
        name: String,
    },
}

/// 全书给角色改名。名字规则与新增角色相同。
pub fn rename_character(
    project: &Project,
    id: i64,
    name: &str,
) -> Result<RenameOutcome, ProjectError> {
    let (narrators, others): (Vec<_>, Vec<_>) = project
        .characters()?
        .into_iter()
        .filter(|c| c.id != id)
        .partition(|c| c.is_narrator);
    let narrators: Vec<String> = narrators.into_iter().map(|c| c.name).collect();
    let name = check_name_text(&narrators, name)?;
    let taken = others
        .into_iter()
        .find(|c| goes_by(&c.name, &c.aliases, name));
    if let Some(c) = taken {
        return Ok(RenameOutcome::Taken {
            character_id: c.id,
            name: c.name,
        });
    }
    project.rename_character(id, name)?;
    Ok(RenameOutcome::Renamed)
}

/// 把草稿写进项目（一个事务），然后给没有声音的角色自动分配声音。
/// 任务不在“待审核”状态时返回 `NotReviewable`；有选角任务正在运行时返回 `Busy`。
pub fn apply_review(
    project: &Project,
    decision: &ReviewDecision,
    ctx: &AssignContext<'_>,
) -> Result<ApplyStats, CastingError> {
    apply_review_with_corrections(project, decision, ctx, &HashMap::new())
}

/// 人工逐句纠正优先于模型判定。目标取自角色表，应用后锁定，之后重跑不会覆盖。
pub fn apply_review_with_corrections(
    project: &Project,
    decision: &ReviewDecision,
    ctx: &AssignContext<'_>,
    corrections: &HashMap<i64, String>,
) -> Result<ApplyStats, CastingError> {
    apply_review_at_version(
        project,
        decision,
        ctx,
        corrections,
        project.review_version()?,
    )
}

pub fn apply_review_at_version(
    project: &Project,
    decision: &ReviewDecision,
    ctx: &AssignContext<'_>,
    corrections: &HashMap<i64, String>,
    version: i64,
) -> Result<ApplyStats, CastingError> {
    apply_with_assignment(
        project,
        decision,
        corrections,
        version,
        &HashMap::new(),
        &|c, relations| assign_voices_with_relations(c, ctx, relations),
    )
}

/// 由调用方提供已验证的固定声音编号，随审核结果在同一事务内写入。
/// `preferred` 按审核列表里的角色名给出已经听过的声音，其余角色交给 `assign`。
pub fn apply_with_assignment(
    project: &Project,
    decision: &ReviewDecision,
    corrections: &HashMap<i64, String>,
    version: i64,
    preferred: &HashMap<String, String>,
    assign: &impl Fn(&[aw_project::VoiceCandidate], &[(i64, i64, u32, u32)]) -> Vec<(i64, String)>,
) -> Result<ApplyStats, CastingError> {
    let _lock = acquire(project.path())?;
    match job_status(project)? {
        Some(job) if job.state == CastingState::PendingReview => {}
        Some(job) if job.state == CastingState::Paused && job.error.is_some() => {
            return Err(ProjectError::Invalid(format!(
                "选角未能应用：{}",
                job.error.unwrap_or_default()
            ))
            .into());
        }
        _ => return Err(CastingError::NotReviewable),
    }
    let plan = build_plan(project, decision, corrections)?;
    let corrected = corrections.keys().copied().collect();
    let stats = project.apply_checked_review(&plan, assign, preferred, &corrected, version)?;
    // 章内新发现的人写回档案，任务期间改的名字写进工程
    sync(project, PersonSource::Chapter)?;
    Ok(stats)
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
fn build_plan(
    project: &Project,
    decision: &ReviewDecision,
    corrections: &HashMap<i64, String>,
) -> Result<ApplyPlan, ProjectError> {
    let cast = ReviewCast::load(project)?;
    let roster = &cast.roster;
    let mut added: Vec<PlanCharacter> = Vec::new();
    for new in &decision.added_characters {
        // 没有台词改给它的不建，也不用核对
        if !corrections.values().any(|n| *n == new.name) {
            continue;
        }
        let name = check_new_character(project, &new.name)?;
        if added
            .iter()
            .any(|c| normalize_name(&c.name) == normalize_name(&name))
        {
            return Err(ProjectError::Invalid(format!("新增的角色“{name}”重复了")));
        }
        added.push(PlanCharacter {
            key: new.name.clone(),
            existing_id: None,
            name,
            aliases: Vec::new(),
            gender: new.gender,
            age: new.age,
            description: String::new(),
        });
    }
    let canon = |n: &str| roster.resolve(n).map(|e| e.name.clone());
    let require = |n: &str| {
        canon(n).ok_or_else(|| ProjectError::Invalid(format!("找不到角色“{n}”，请重新核对")))
    };
    let rejected: HashSet<String> = decision
        .rejected_characters
        .iter()
        .filter_map(|n| roster.resolve(n))
        .filter(|e| e.existing_id.is_none())
        .map(|e| e.name.clone())
        .collect();
    // 合并：from → into（沿链追到底，防环）
    let mut merged: HashMap<String, String> = HashMap::new();
    for (from, into) in &decision.accepted_merges {
        let (f, i) = (require(from)?, require(into)?);
        if rejected.contains(&f) || rejected.contains(&i) {
            return Err(ProjectError::Invalid(format!(
                "合并“{f}”到“{i}”与拒绝角色的选择冲突，请重新核对"
            )));
        }
        if f != i
            && let Some(previous) = merged.insert(f.clone(), i.clone())
            && previous != i
        {
            return Err(ProjectError::Invalid(format!(
                "“{f}”有多个合并目标，请只保留一个"
            )));
        }
    }
    reject_cycles(&merged)?;
    // 先消除链式跳转，台词和整条链上的别名都归最终角色。
    let mut targets = HashMap::new();
    for (from, into) in &merged {
        let mut dest = into;
        while let Some(next) = merged.get(dest) {
            dest = next;
        }
        targets.insert(from.as_str(), dest.as_str());
    }

    let mut lines = Vec::new();
    let mut used = HashSet::new();
    let mut corrected = 0;
    for d in project.casting_drafts()? {
        let speaker = if let Some(name) = corrections.get(&d.segment_id) {
            let name = if added.iter().any(|c| c.key == *name) {
                name.clone()
            } else {
                require(name)?
            };
            if rejected.contains(&name) {
                return Err(ProjectError::Invalid(format!(
                    "纠正目标“{name}”已被拒绝，请重新核对"
                )));
            }
            corrected += 1;
            Some(name)
        } else {
            cast.speaker(&d)
                .map(|e| e.name.clone())
                .filter(|n| !rejected.contains(n))
        };
        let key = speaker.map(|name| targets.get(name.as_str()).map_or(name, |s| s.to_string()));
        if let Some(k) = &key {
            used.insert(k.clone());
        }
        lines.push(PlanLine {
            segment_id: d.segment_id,
            character_key: key,
            emotion: d.emotion,
            intensity: d.intensity,
            confidence: d.confidence,
        });
    }
    if corrected != corrections.len() {
        return Err(ProjectError::Invalid(
            "纠正的台词已锁定或不在本次草稿中，请重新核对".into(),
        ));
    }
    // 按角色表顺序收集，避免 HashMap 遍历顺序影响持久化结果。
    let mut inherited: HashMap<&str, Vec<String>> = HashMap::new();
    for e in roster.entries() {
        if let Some(dest) = targets.get(e.name.as_str()) {
            inherited.entry(dest).or_default().extend(
                std::iter::once(&e.name)
                    .chain(&e.aliases)
                    // 接受合并只说明这一处是他，泛称不能变成全书别名
                    .filter(|n| !roster.is_local(n))
                    .cloned(),
            );
        }
    }
    let characters = roster
        .entries()
        .iter()
        .filter(|e| !merged.contains_key(&e.name))
        .filter(|e| e.existing_id.is_some() || used.contains(&e.name))
        .filter(|e| e.existing_id.is_some() || !crate::prompt::is_reserved_name(&e.name))
        .map(|e| {
            // 局部称谓的区分后缀只在草稿里用，工程里的角色名和别名都用显示名。
            let name = if e.existing_id.is_some() {
                e.name.clone()
            } else {
                crate::display_name(&e.name).to_owned()
            };
            let mut aliases = e.aliases.clone();
            aliases.extend(inherited.remove(e.name.as_str()).unwrap_or_default());
            let mut seen = HashSet::from([normalize_name(&name)]);
            let aliases: Vec<String> = aliases
                .iter()
                .map(|a| crate::display_name(a).to_owned())
                .filter(|a| seen.insert(normalize_name(a)))
                .collect();
            PlanCharacter {
                key: e.name.clone(),
                existing_id: e.existing_id,
                name,
                aliases,
                gender: e.gender,
                age: e.age,
                description: e.description.clone(),
            }
        })
        .chain(added)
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
    project.discard_casting()?;
    Ok(sync(project, PersonSource::Project)?)
}
