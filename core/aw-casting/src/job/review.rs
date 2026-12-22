// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 待审核的内容（设计 §3.4、§7 审核面板）：本次涉及的角色（新角色与已有角色）、台词数、
//! 合并建议、判为“未知”的句数。

use std::collections::HashMap;

use aw_project::{AgeGroup, Gender, Project, ProjectError};

use crate::{Roster, RosterEntry};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCharacter {
    /// 内部区分键：审核决定（拒绝、合并）用它指代角色。局部称谓带“〔章-批〕”后缀。
    pub name: String,
    /// 界面显示与应用到工程的角色名（不带后缀）。
    pub display_name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    /// 已有角色的 id；新角色为空。
    pub existing_id: Option<i64>,
    /// 本次判给这个角色的句数。
    pub line_count: u32,
    /// 第一句判给它的台词（试听用）。
    pub sample_segment_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CastingReview {
    /// 新角色在前（按台词数降序），已有角色在后。
    pub characters: Vec<ReviewCharacter>,
    /// (from, into)：建议把 from 并进 into。
    pub merge_suggestions: Vec<(String, String)>,
    /// 判为“未知”的句数（应用后说话人不变）。
    pub unknown_lines: u32,
}

/// 项目已有角色（不含旁白）+ 草稿角色合成的角色表。
pub(crate) fn project_roster(project: &Project) -> Result<Roster, ProjectError> {
    let existing = project
        .characters()?
        .into_iter()
        .filter(|c| !c.is_narrator)
        .map(|c| RosterEntry {
            name: c.name,
            aliases: c.aliases,
            gender: c.gender,
            age: c.age,
            description: c.description,
            existing_id: Some(c.id),
            first_seen_segment: None,
        });
    let draft_rows = project.casting_draft_characters()?;
    let mutual: Vec<(String, String)> = draft_rows
        .iter()
        .flat_map(|d| {
            d.merge_into
                .iter()
                .map(|into| (d.name.clone(), into.clone()))
        })
        .collect();
    let drafts = draft_rows.into_iter().map(|d| RosterEntry {
        name: d.name,
        aliases: d.aliases,
        gender: d.gender,
        age: d.age,
        description: d.description,
        existing_id: None,
        first_seen_segment: d.first_seen_segment,
    });
    let mut roster = Roster::new(existing.chain(drafts).collect());
    roster.restore_mutual(mutual);
    Ok(roster)
}

pub fn review(project: &Project) -> Result<CastingReview, ProjectError> {
    let roster = project_roster(project)?;
    let mut counts: HashMap<String, (u32, i64)> = HashMap::new();
    let mut unknown_lines = 0;
    for d in project.casting_drafts()? {
        match d.speaker_name.as_deref().and_then(|n| roster.resolve(n)) {
            Some(e) => {
                let c = counts.entry(e.name.clone()).or_insert((0, d.segment_id));
                c.0 += 1;
            }
            None => unknown_lines += 1,
        }
    }
    let mut characters: Vec<ReviewCharacter> = roster
        .entries()
        .iter()
        .filter_map(|e| {
            let (line_count, sample) = counts
                .get(&e.name)
                .copied()
                .map_or((0, None), |(n, s)| (n, Some(s)));
            (e.existing_id.is_none() || line_count > 0).then(|| ReviewCharacter {
                name: e.name.clone(),
                display_name: crate::display_name(&e.name).to_owned(),
                aliases: e.aliases.clone(),
                gender: e.gender,
                age: e.age,
                description: e.description.clone(),
                existing_id: e.existing_id,
                line_count,
                sample_segment_id: sample,
            })
        })
        .collect();
    characters.sort_by_key(|c| (c.existing_id.is_some(), std::cmp::Reverse(c.line_count)));
    Ok(CastingReview {
        characters,
        merge_suggestions: roster.merge_suggestions(),
        unknown_lines,
    })
}
