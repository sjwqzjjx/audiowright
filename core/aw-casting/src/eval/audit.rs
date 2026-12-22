// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 离线复核。排序只读风险和置信度，抽检、金标及本地修改不参与排序。

use super::{Gold, Scoring, matched_character, strict_names};
use crate::{Batch, Roster, RuleHint, normalize_name};
use std::collections::HashSet;

/// 仅考察金标里不含歧义的严格别名。角色表必须把别名解析到同一身份。
pub fn alias_coverage(gold: &Gold, roster: &Roster) -> (usize, usize) {
    let mut aliases = HashSet::new();
    let mut hits = 0;
    for c in &gold.characters {
        for alias in strict_names(gold, &c.name).into_iter().skip(1) {
            if alias == normalize_name(&c.name)
                || matched_character(gold, &alias, Scoring::Exact) != Some(c.name.as_str())
                || !aliases.insert(alias.clone())
            {
                continue;
            }
            if let Some(entry) = roster.resolve(&alias)
                && roster.resolve(&c.name) == Some(entry)
            {
                hits += 1;
            }
        }
    }
    (hits, aliases.len())
}

/// 复用当前场景排序。实验放宽名单时，以角色表顺序补足生产候选之外的位置。
pub fn candidates<'a>(
    roster: &'a Roster,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    limit: usize,
) -> Vec<&'a str> {
    let mut names: Vec<_> = crate::scene::candidates(roster, batch, hints)
        .into_iter()
        .take(limit)
        .map(|e| e.name.as_str())
        .collect();
    for entry in roster.entries() {
        if names.len() == limit {
            break;
        }
        if !crate::roster::is_contextual(&entry.name)
            && crate::schema::valid_name(&entry.name)
            && !crate::prompt::is_reserved_name(&entry.name)
            && !names.contains(&entry.name.as_str())
        {
            names.push(&entry.name);
        }
    }
    names
}

#[derive(Clone, Copy, Debug)]
pub struct ReviewCase {
    pub confidence: Option<f32>,
    /// 值越大优先级越高。由回放方提供，不能从金标或改后结果推算。
    pub risk: u8,
    pub raw_error: bool,
    /// 本地复核产生修改时记录修改后的错误状态。未修改为 None。
    pub edited_error: Option<bool>,
    pub review_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReviewStats {
    pub eligible: usize,
    pub raw_errors: usize,
    pub reviewed: usize,
    pub found: usize,
    pub false_alarms: usize,
    pub edits: usize,
    pub applied_errors: usize,
    pub elapsed_ms: u64,
}

impl ReviewStats {
    pub fn edits_per_thousand(&self) -> Option<f64> {
        (self.eligible > 0).then(|| 1000.0 * self.edits as f64 / self.eligible as f64)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Audit {
    pub sample: Vec<usize>,
    pub sample_errors: usize,
    pub threshold: ReviewStats,
    pub risk: ReviewStats,
}

/// 固定种子打乱抽检顺序，再从两组队列同时排除抽检项。其余台词最多查前 10%。
/// 原阈值只查有置信度且低于 0.8 的台词，按原文顺序。风险相同时保持原文顺序。
pub fn compare(rows: &[ReviewCase], seed: u64, sample_size: usize, budget_ms: u64) -> Audit {
    let mut indices: Vec<_> = (0..rows.len()).collect();
    let mut state = seed;
    for i in 0..sample_size.min(rows.len()) {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let j = i + ((state as u128 * (rows.len() - i) as u128) >> 64) as usize;
        indices.swap(i, j);
    }
    let mut eligible = indices.split_off(sample_size.min(rows.len()));
    eligible.sort_unstable();
    let raw_errors = eligible.iter().filter(|&&i| rows[i].raw_error).count();
    let n = eligible.len();
    let measure = |queue: &[usize]| {
        let mut s = ReviewStats {
            eligible: n,
            raw_errors,
            reviewed: 0,
            found: 0,
            false_alarms: 0,
            edits: 0,
            applied_errors: raw_errors,
            elapsed_ms: 0,
        };
        for &i in queue.iter().take(n.div_ceil(10)) {
            let r = rows[i];
            if r.review_ms > budget_ms - s.elapsed_ms {
                break;
            }
            s.elapsed_ms += r.review_ms;
            s.reviewed += 1;
            s.found += usize::from(r.raw_error);
            s.false_alarms += usize::from(!r.raw_error);
            if let Some(error) = r.edited_error {
                s.edits += 1;
                s.applied_errors = s.applied_errors - usize::from(r.raw_error) + usize::from(error);
            }
        }
        s
    };
    let low: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|&i| rows[i].confidence.is_some_and(|c| c < 0.8))
        .collect();
    eligible.sort_by_key(|&i| std::cmp::Reverse(rows[i].risk));
    Audit {
        sample_errors: indices.iter().filter(|&&i| rows[i].raw_error).count(),
        sample: indices,
        threshold: measure(&low),
        risk: measure(&eligible),
    }
}
