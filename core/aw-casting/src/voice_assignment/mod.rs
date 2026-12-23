// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 只读试配。两个方案共享角色、目录和关系；已配声音无论来自人工还是旧选角都固定。

mod book;
pub use book::book_assignments;

use crate::VoiceEngineKind;
use aw_project::{AgeGroup, Gender, VoiceCandidate};
use aw_text::Lang;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

/// 与静态内置目录不同，本机声音的编号和属性由调用方在试配时提供。
#[derive(Debug, Clone)]
pub struct AssignmentVoice {
    pub id: String,
    pub engine: VoiceEngineKind,
    pub languages: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub style: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Role {
    pub character_id: i64,
    pub name: String,
    pub line_count: u32,
    pub voice_id: Option<String>,
    pub locked: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Conflict {
    pub character_id: i64,
    pub other_character_id: Option<i64>,
    pub reason: &'static str,
    pub turns: u32,
    pub scenes: u32,
}

#[derive(Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub roles: Vec<Role>,
    pub conflicts: Vec<Conflict>,
    pub adjacent_collisions: u64,
    pub scene_collisions: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plans {
    pub greedy: Plan,
    pub local_swap: Plan,
}

/// 两个角色的编号、相邻换人次数、近场共现次数。
pub type Relation = (i64, i64, u32, u32);

impl AssignmentVoice {
    fn age_gap(&self, age: AgeGroup) -> u8 {
        if self.age == AgeGroup::Unknown || age == AgeGroup::Unknown {
            0
        } else {
            self.age.rank().abs_diff(age.rank())
        }
    }

    fn suits(&self, role: &VoiceCandidate) -> bool {
        (role.gender == Gender::Unknown
            || self.gender == Gender::Unknown
            || self.gender == role.gender)
            && self.age_gap(role.age) <= 1
    }

    // 风格、年龄和性别是听感距离的近似。缺少属性不作为两种声音有差异的证据。
    fn similarity(&self, other: &Self) -> u64 {
        let style = !self.style.is_empty() && !other.style.is_empty() && self.style != other.style;
        let gender = self.gender != Gender::Unknown
            && other.gender != Gender::Unknown
            && self.gender != other.gender;
        6 - u64::from(self.age_gap(other.age)) - u64::from(style) - 2 * u64::from(gender)
    }
}

#[derive(Clone, Copy)]
struct Edge {
    other: usize,
    turns: u32,
    scenes: u32,
}

/// 按字段顺序比较。再多的远场改善也不能抵消直接对话多撞一次。
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    adjacent: u64,
    scene: u64,
    shared_leads: u64,
    penalty: u64,
}

struct Assignment<'a> {
    roles: Vec<&'a VoiceCandidate>,
    voices: BTreeMap<&'a str, &'a AssignmentVoice>,
    lang: Lang,
    neighbors: Vec<Vec<Edge>>,
    selected: Vec<Option<&'a str>>,
    usage: HashMap<&'a str, u64>,
}

impl<'a> Assignment<'a> {
    /// 单换时按其他角色占用次数计复用代价。互换不改变占用总数和双方之间的距离，
    /// 只需把两人各自对外的边计入同一份代价。
    fn add_cost(&self, cost: &mut Cost, i: usize, v: &AssignmentVoice, partner: Option<usize>) {
        let role = self.roles[i];
        let foreign = v.languages.first().and_then(|s| Lang::from_code(s)) != Some(self.lang);
        let unknown_age = role.age != AgeGroup::Unknown && v.age == AgeGroup::Unknown;
        let unknown_gender = role.gender != Gender::Unknown && v.gender == Gender::Unknown;
        let fit = 4 * u64::from(v.age_gap(role.age))
            + 2 * u64::from(unknown_age)
            + 3 * u64::from(unknown_gender)
            + u64::from(foreign);
        cost.penalty += fit * u64::from(role.line_count.max(1));
        // 试听取台词最多的三人。即使分属不同章节，也优先给他们不同的声音。
        const LEADS: usize = 3;
        if i < LEADS && role.line_count > 0 {
            for (j, &voice) in self.selected.iter().take(LEADS).enumerate() {
                if j != i
                    && Some(j) != partner
                    && self.roles[j].line_count > 0
                    && voice == Some(&v.id)
                {
                    cost.shared_leads += 1;
                }
            }
        }
        if partner.is_none() {
            let used = self.usage.get(v.id.as_str()).copied().unwrap_or_default();
            cost.penalty += 8 * (used - u64::from(self.selected[i] == Some(&v.id)));
        }
        for &Edge {
            other,
            turns,
            scenes,
        } in &self.neighbors[i]
        {
            if Some(other) == partner {
                continue;
            }
            let Some(id) = self.selected[other] else {
                continue;
            };
            if id == v.id {
                cost.adjacent += u64::from(turns);
                cost.scene += u64::from(scenes);
            }
            if let Some(peer) = self.voices.get(id) {
                cost.penalty += v.similarity(peer) * (2 * u64::from(turns) + u64::from(scenes));
            }
        }
    }

    fn choose(&mut self, i: usize) -> bool {
        let current = self.selected[i];
        let mut best = None;
        for (&id, &v) in &self.voices {
            if !v.suits(self.roles[i]) {
                continue;
            }
            let mut cost = Cost::default();
            self.add_cost(&mut cost, i, v, None);
            // 同分不动，首次分配按声音编号稳定决胜。
            let key = (cost, current != Some(id), id);
            if best.as_ref().is_none_or(|old| &key < old) {
                best = Some(key);
            }
        }
        let Some((_, _, id)) = best else { return false };
        if current == Some(id) {
            return false;
        }
        if let Some(old) = current {
            *self.usage.get_mut(old).unwrap() -= 1;
        }
        self.selected[i] = Some(id);
        *self.usage.entry(id).or_default() += 1;
        true
    }

    fn try_swap(&mut self, i: usize, j: usize) -> bool {
        if self.roles[j].voice_id.is_some() || self.selected[i] == self.selected[j] {
            return false;
        }
        let (Some(a), Some(b)) = (self.selected[i], self.selected[j]) else {
            return false;
        };
        let (a, b) = (self.voices[a], self.voices[b]);
        if !a.suits(self.roles[j]) || !b.suits(self.roles[i]) {
            return false;
        }
        let mut before = Cost::default();
        let mut after = Cost::default();
        self.add_cost(&mut before, i, a, Some(j));
        self.add_cost(&mut before, j, b, Some(i));
        self.add_cost(&mut after, i, b, Some(j));
        self.add_cost(&mut after, j, a, Some(i));
        if after < before {
            self.selected.swap(i, j);
            return true;
        }
        false
    }

    fn improve(&mut self) {
        // 小阵容全试。长篇只检查最常对话的 16 人，由邻居更多的一方发起，避免反复扫描主角。
        const LIMIT: usize = 16;
        for _ in 0..4 {
            let mut changed = false;
            for i in (0..self.roles.len()).rev() {
                if self.roles[i].voice_id.is_some() || self.selected[i].is_none() {
                    continue;
                }
                changed |= self.choose(i);
                if self.roles.len() <= 2 * LIMIT {
                    changed |= (0..i).any(|j| self.try_swap(i, j));
                } else {
                    for k in 0..self.neighbors[i].len().min(LIMIT) {
                        let j = self.neighbors[i][k].other;
                        if self.neighbors[j].len() <= self.neighbors[i].len() && self.try_swap(i, j)
                        {
                            changed = true;
                            break;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn plan(&self) -> Plan {
        let mut plan = Plan::default();
        for (i, r) in self.roles.iter().enumerate() {
            let id = self.selected[i];
            plan.roles.push(Role {
                character_id: r.id,
                name: r.name.clone(),
                line_count: r.line_count,
                voice_id: id.map(str::to_owned),
                locked: r.voice_id.is_some(),
            });
            let reason = match id {
                None => "没有符合语言、本机设置和角色条件的可用声音",
                Some(v) if !self.voices.contains_key(v) => "已配声音不可用于本次试配，保留原设置",
                _ => continue,
            };
            plan.conflicts.push(Conflict {
                character_id: r.id,
                other_character_id: None,
                reason,
                turns: 0,
                scenes: 0,
            });
        }
        for (i, edges) in self.neighbors.iter().enumerate() {
            for &Edge {
                other,
                turns,
                scenes,
            } in edges
            {
                let (a, b) = (self.roles[i].id, self.roles[other].id);
                if a >= b || self.selected[i].is_none() || self.selected[i] != self.selected[other]
                {
                    continue;
                }
                plan.adjacent_collisions += u64::from(turns);
                plan.scene_collisions += u64::from(scenes);
                plan.conflicts.push(Conflict {
                    character_id: a,
                    other_character_id: Some(b),
                    turns,
                    scenes,
                    reason: if turns > 0 {
                        "相邻对白使用同一声音"
                    } else {
                        "同场角色使用同一声音"
                    },
                });
            }
        }
        plan.conflicts
            .sort_by_key(|c| (c.character_id, c.other_character_id));
        plan
    }
}

/// 在相同硬约束和目录下，先按戏份贪心，再从该解做有限轮严格改进。
pub fn compare_assignments(
    characters: &[VoiceCandidate],
    available: &[AssignmentVoice],
    lang: Lang,
    narrator: Option<&str>,
    local_only: bool,
    relations: &[Relation],
) -> Plans {
    let mut roles: Vec<_> = characters.iter().collect();
    roles.sort_by_key(|r| (Reverse(r.line_count), r.id));
    let indices: HashMap<_, _> = roles.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
    let mut neighbors = vec![Vec::new(); roles.len()];
    for &(a, b, turns, scenes) in relations {
        if a == b || (turns == 0 && scenes == 0) {
            continue;
        }
        if let (Some(&i), Some(&j)) = (indices.get(&a), indices.get(&b)) {
            neighbors[i].push(Edge {
                other: j,
                turns,
                scenes,
            });
            neighbors[j].push(Edge {
                other: i,
                turns,
                scenes,
            });
        }
    }
    for edges in &mut neighbors {
        edges.sort_by_key(|e| (Reverse(e.turns), Reverse(e.scenes), e.other));
    }
    let voices = available
        .iter()
        .filter(|v| !v.id.trim().is_empty() && Some(v.id.as_str()) != narrator)
        .filter(|v| {
            !local_only || (v.engine == VoiceEngineKind::Local && !v.id.starts_with("volc:"))
        })
        .filter(|v| v.languages.iter().any(|l| Lang::from_code(l) == Some(lang)))
        .map(|v| (v.id.as_str(), v))
        .collect();
    let selected: Vec<_> = roles.iter().map(|r| r.voice_id.as_deref()).collect();
    let mut usage = HashMap::new();
    for &id in selected.iter().flatten() {
        *usage.entry(id).or_default() += 1;
    }
    let mut assignment = Assignment {
        roles,
        voices,
        lang,
        neighbors,
        selected,
        usage,
    };
    for i in 0..assignment.roles.len() {
        if assignment.roles[i].voice_id.is_none() {
            assignment.choose(i);
        }
    }
    let greedy = assignment.plan();
    assignment.improve();
    Plans {
        greedy,
        local_swap: assignment.plan(),
    }
}
