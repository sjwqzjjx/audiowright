// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 待审核的内容（设计 §3.4、§7 审核面板）：本次涉及的角色（新角色与已有角色）、台词数、
//! 合并建议、判为“未知”的句数。

use std::collections::HashMap;

use aw_project::{AgeGroup, Gender, Project, ProjectError};

use crate::dossier::cast::ReviewCast;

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
    /// `merge_suggestions` 里证据不足、要用户逐条决定的（化名、双重身份、没有同时出现过），
    /// 一键应用时不带上。
    pub doubtful_merges: Vec<(String, String)>,
    /// 判为“未知”的句数（应用后说话人不变）。
    pub unknown_lines: u32,
}

pub fn review(project: &Project) -> Result<CastingReview, ProjectError> {
    let cast = ReviewCast::load(project)?;
    let roster = &cast.roster;
    let mut counts: HashMap<String, (u32, i64)> = HashMap::new();
    let mut unknown_lines = 0;
    for d in project.casting_drafts()? {
        match cast.speaker(&d) {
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
            // 档案和工程里的人没有台词就不列
            let known = e.existing_id.is_some() || e.person_id.is_some();
            (!known || line_count > 0).then(|| ReviewCharacter {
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
    // 只给本次列出的人提建议；并进去的那个可以是没出场的已有角色
    let listed: std::collections::HashSet<&str> =
        characters.iter().map(|c| c.name.as_str()).collect();
    let merge_suggestions: Vec<(String, String)> = cast
        .merge_suggestions()
        .into_iter()
        .filter(|(from, into)| {
            let role = |n: &str| {
                let e = roster.entries().iter().find(|e| e.name == n);
                e.is_some_and(|e| e.existing_id.is_some())
            };
            listed.contains(from.as_str()) && (listed.contains(into.as_str()) || role(into))
        })
        .collect();
    let doubtful = merge_suggestions.iter().filter(|m| cast.is_doubtful(m));
    Ok(CastingReview {
        characters,
        doubtful_merges: doubtful.cloned().collect(),
        merge_suggestions,
        unknown_lines,
    })
}
