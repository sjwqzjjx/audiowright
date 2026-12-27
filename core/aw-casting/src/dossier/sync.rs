// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 档案与工程角色的核对：工程里新增的角色补进档案，已改的名字以工程为准，
//! 用户在任务期间做的修改等任务结束后写进工程。

use std::collections::{HashMap, HashSet};

use aw_project::{
    AgeGroup, CastingState, CharacterInfo, Gender, Person, PersonKind, PersonSource, Project,
    ProjectError, SwitchOutcome, VoiceSwitch,
};

use super::cast::{by_id, root};
use crate::normalize_name;
use crate::roster::is_contextual;

/// 选角任务是否已结束（没有任务，或已应用、放弃）。
pub(crate) fn idle(project: &Project) -> Result<bool, ProjectError> {
    Ok(project
        .casting_job()?
        .is_none_or(|j| j.state == CastingState::Idle))
}

/// 核对一次。`found` 是补进档案的角色从哪来：任务开始前补的是工程原有角色，应用后补的是章内新人。
pub(crate) fn sync(project: &Project, found: PersonSource) -> Result<(), ProjectError> {
    link(project, found)?;
    follow_aliases(project)?;
    if idle(project)? {
        write_back(project)?;
    }
    Ok(())
}

fn roles(project: &Project) -> Result<Vec<CharacterInfo>, ProjectError> {
    let all = project.characters()?;
    Ok(all.into_iter().filter(|c| !c.is_narrator).collect())
}

/// 每个工程角色对应一个条目：同名的连上，没有的新建；没有待写修改的以工程为准。
fn link(project: &Project, found: PersonSource) -> Result<(), ProjectError> {
    let people = project.people()?;
    let roles = roles(project)?;
    let mut same_name: HashMap<String, usize> = HashMap::new();
    for c in &roles {
        *same_name.entry(normalize_name(&c.name)).or_default() += 1;
    }
    let linked: HashSet<i64> = people.iter().filter_map(|p| p.character_id).collect();
    let mut free: HashMap<String, &Person> = people
        .iter()
        .rev()
        .filter(|p| p.character_id.is_none())
        .map(|p| (normalize_name(&p.name), p))
        .collect();
    let characters: HashMap<i64, &CharacterInfo> = roles.iter().map(|c| (c.id, c)).collect();
    let ids = by_id(&people);
    let mut changed: Vec<(&Person, Person)> = Vec::new();
    let mut fresh: Vec<Person> = Vec::new();
    for p in &people {
        let Some(c) = p.character_id.and_then(|id| characters.get(&id)) else {
            continue;
        };
        let mut next = p.clone();
        // 撤销合并后两个角色又各自存在，档案跟着分开
        let other = root(&ids, p.id).and_then(|r| r.character_id);
        if p.merged_into.is_some() && !p.pending && other.is_some_and(|id| id != c.id) {
            next.merged_into = None;
        }
        if !p.pending {
            follow(&mut next, c);
        }
        if next != *p {
            changed.push((p, next));
        }
    }
    let mut new_id = 0;
    for c in roles.iter().filter(|c| !linked.contains(&c.id)) {
        let key = normalize_name(&c.name);
        if same_name.get(&key) != Some(&1) {
            // 几个“少年”分不清谁是谁，不进档案，照旧按场合处理
            continue;
        }
        let known = free.remove(&key);
        let mut next = match known {
            Some(p) => p.clone(),
            None => {
                new_id -= 1;
                Person {
                    id: new_id,
                    name: c.name.clone(),
                    aliases: Vec::new(),
                    gender: Gender::Unknown,
                    age: AgeGroup::Unknown,
                    description: String::new(),
                    kind: if is_contextual(&c.name) {
                        PersonKind::Group
                    } else {
                        PersonKind::Person
                    },
                    source: found,
                    mentions: 0,
                    chapter_count: 0,
                    first_chapter: None,
                    evidence_segment: None,
                    character_id: None,
                    merged_into: None,
                    locked: false,
                    excluded: false,
                    pending: false,
                }
            }
        };
        next.character_id = Some(c.id);
        if next.kind == PersonKind::Other {
            next.kind = PersonKind::Person;
        }
        if !next.pending {
            follow(&mut next, c);
        }
        // 撤销合并后角色又回来了，另一边也还在，档案跟着分开
        let other = root(&ids, next.id).and_then(|r| r.character_id);
        if next.merged_into.is_some() && other.is_some_and(|id| id != c.id) {
            next.merged_into = None;
        }
        match known {
            Some(p) => changed.push((p, next)),
            None => fresh.push(next),
        }
    }
    project.replace_people(&changed)?;
    project.write_people(&fresh)
}

/// 名字、性别、年龄以工程角色为准。工程里不知道的保留档案的。
fn follow(p: &mut Person, c: &CharacterInfo) {
    if p.name != c.name {
        let old = std::mem::replace(&mut p.name, c.name.clone());
        p.aliases.retain(|a| *a != c.name);
        if !is_contextual(&old) && !p.aliases.contains(&old) {
            p.aliases.push(old);
        }
    }
    if c.gender != Gender::Unknown {
        p.gender = c.gender;
    }
    if c.age != AgeGroup::Unknown {
        p.age = c.age;
    }
    if !c.description.is_empty() {
        p.description.clone_from(&c.description);
    }
}

/// 名字已经是某个工程角色的别名（审核时合并过）的条目，并进那个角色。
fn follow_aliases(project: &Project) -> Result<(), ProjectError> {
    let people = project.people()?;
    let ids = by_id(&people);
    // “执法者”这类角色名下的专名多半是以前错并进去的，不跟着并
    let linked: HashMap<i64, i64> = people
        .iter()
        .filter(|p| p.kind != PersonKind::Group || p.locked)
        .filter_map(|p| Some((p.character_id?, root(&ids, p.id)?.id)))
        .collect();
    let mut owner: HashMap<String, Option<i64>> = HashMap::new();
    for c in roles(project)? {
        let Some(&id) = linked.get(&c.id) else {
            continue;
        };
        for a in c.aliases.iter().filter(|a| !is_contextual(a)) {
            owner
                .entry(normalize_name(a))
                // 两个角色都有的别名不算
                .and_modify(|v| *v = v.filter(|v| *v == id))
                .or_insert(Some(id));
        }
    }
    // 用户说过“不是同一人”的不并；其余即使改过性别年龄，在角色库里合并过就跟着合并
    let refused: HashSet<(i64, i64)> = project
        .person_hints()?
        .iter()
        .filter(|h| h.dismissed)
        .flat_map(|h| [(h.from, h.into), (h.into, h.from)])
        .collect();
    let changed: Vec<(&Person, Person)> = people
        .iter()
        .filter(|p| p.character_id.is_none() && p.merged_into.is_none())
        .filter(|p| !p.excluded && p.kind == PersonKind::Person)
        .filter_map(|p| {
            let into = owner.get(&normalize_name(&p.name)).copied().flatten()?;
            // 角色本来就要移交给这个人的，不能反过来并
            (into != p.id && !refused.contains(&(p.id, into))).then(|| {
                let merged_into = Some(into);
                (
                    p,
                    Person {
                        merged_into,
                        ..p.clone()
                    },
                )
            })
        })
        .collect();
    project.replace_people(&changed)
}

/// 把任务期间的改名、改性别年龄写进工程。新名字这时已被别的角色占用的先留着。
fn write_back(project: &Project) -> Result<(), ProjectError> {
    let mut done: Vec<(&Person, Person)> = Vec::new();
    let people = project.people()?;
    for p in &people {
        let Some(id) = p
            .character_id
            .filter(|_| p.pending && p.merged_into.is_none())
        else {
            continue;
        };
        // 前一条可能刚改过名，每次重新读
        let roles = roles(project)?;
        let Some(c) = roles.iter().find(|c| c.id == id) else {
            continue;
        };
        let taken = roles
            .iter()
            .any(|o| o.id != id && normalize_name(&o.name) == normalize_name(&p.name));
        if taken {
            continue;
        }
        if c.name != p.name {
            project.rename_character(id, &p.name)?;
        }
        if (c.gender, c.age) != (p.gender, p.age) {
            project.set_character_traits(id, p.gender, p.age)?;
        }
        let pending = false;
        done.push((
            p,
            Person {
                pending,
                ..p.clone()
            },
        ));
    }
    project.replace_people(&done)
}

/// 任务期间合并的，任务结束后写进工程：两边都有工程角色就合并，只有一边有就移交过去。
/// 返回没能写入的个数（范围太大、合并后无法撤销的留给用户在角色库里处理）。
pub(crate) fn merge_characters(project: &Project, fallback: &str) -> Result<u32, ProjectError> {
    if !idle(project)? {
        return Ok(0);
    }
    let waiting: Vec<i64> = project
        .people()?
        .iter()
        .filter(|p| p.pending && p.merged_into.is_some())
        .map(|p| p.id)
        .collect();
    let mut left = 0;
    for id in waiting {
        // 前一个可能刚把角色移交过去，每次重新读
        let people = project.people()?;
        let ids = by_id(&people);
        let (Some(p), Some(into)) = (ids.get(&id), root(&ids, id)) else {
            continue;
        };
        let mut changed = vec![Person {
            pending: false,
            character_id: None,
            ..(*p).clone()
        }];
        match (p.character_id, into.character_id) {
            (Some(from), Some(to)) if from != to => {
                let merge = VoiceSwitch::Merge { from, into: to };
                let plan = project.preview_voice_switch(merge, fallback)?;
                let outcome = project.accept_voice_switch_with(&plan, None, false)?;
                if !matches!(outcome, SwitchOutcome::Applied(_)) {
                    left += 1;
                    continue;
                }
            }
            // 名字随并进的那个人，由 write_back 改
            (Some(role), None) => changed.push(Person {
                character_id: Some(role),
                pending: true,
                ..into.clone()
            }),
            _ => {}
        }
        project.write_people(&changed)?;
    }
    Ok(left)
}
