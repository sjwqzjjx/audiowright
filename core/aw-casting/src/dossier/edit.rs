// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 用户查看和修改角色档案。没有选角任务时立即写进工程；有任务时先记在档案里，
//! 应用或放弃后再写入。用户的决定优先于 AI，重新整理时保留。

use std::collections::HashSet;

use aw_project::{
    AgeGroup, Gender, Person, PersonHint, PersonKind, PersonSource, Project, ProjectError,
};

use super::cast::{ReviewCast, by_id, root};
use super::sync::{idle, merge_characters, sync};
use crate::normalize_name;

/// 档案里的一个人（已并走的列在 `merged` 里）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonView {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub mentions: u32,
    pub chapter_count: u32,
    pub character_id: Option<i64>,
    /// 名字像一类人（如“执法者”），请用户确认。
    pub maybe_group: bool,
    /// 用户标记“不是一个人”。
    pub excluded: bool,
    /// 并进来的条目：（编号，名字），可以拆开。
    pub merged: Vec<(i64, String)>,
}

/// “可能是同一人”。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintView {
    pub from: i64,
    pub from_name: String,
    pub into: i64,
    pub into_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DossierView {
    /// 是否已经认识过全书人物。
    pub ready: bool,
    pub people: Vec<PersonView>,
    pub hints: Vec<HintView>,
}

/// 改名的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonRename {
    Renamed,
    /// 这个名字已经是另一个人的名字或别名，什么都没改。
    Taken {
        person_id: Option<i64>,
        name: String,
    },
}

pub fn dossier(project: &Project) -> Result<DossierView, ProjectError> {
    let people = project.people()?;
    let ids = by_id(&people);
    let alive = |p: &Person| p.kind == PersonKind::Person || p.excluded || p.character_id.is_some();
    let views: Vec<PersonView> = people
        .iter()
        .filter(|p| p.merged_into.is_none() && alive(p))
        .map(|p| {
            let merged: Vec<&Person> = people
                .iter()
                .filter(|k| k.id != p.id && root(&ids, k.id).is_some_and(|r| r.id == p.id))
                .collect();
            let mut seen = HashSet::from([normalize_name(&p.name)]);
            let aliases = p
                .aliases
                .iter()
                .chain(
                    merged
                        .iter()
                        .flat_map(|k| std::iter::once(&k.name).chain(&k.aliases)),
                )
                .filter(|a| seen.insert(normalize_name(a)))
                .cloned()
                .collect();
            PersonView {
                id: p.id,
                name: p.name.clone(),
                aliases,
                gender: p.gender,
                age: p.age,
                description: p.description.clone(),
                mentions: p.mentions + merged.iter().map(|k| k.mentions).sum::<u32>(),
                chapter_count: merged
                    .iter()
                    .map(|k| k.chapter_count)
                    .fold(p.chapter_count, u32::max),
                character_id: p
                    .character_id
                    .or_else(|| merged.iter().find_map(|k| k.character_id)),
                maybe_group: p.kind == PersonKind::Group && !p.excluded && !p.locked,
                excluded: p.excluded,
                merged: merged.iter().map(|k| (k.id, k.name.clone())).collect(),
            }
        })
        .collect();
    let rows = project.person_hints()?;
    let mut pairs = HashSet::new();
    let refused: HashSet<(i64, i64)> = rows
        .iter()
        .filter(|h| h.dismissed)
        .flat_map(|h| [(h.from, h.into), (h.into, h.from)])
        .collect();
    let hints =
        rows.iter()
            .filter(|h| !h.dismissed)
            .filter_map(|h| {
                let (a, b) = (root(&ids, h.from)?, root(&ids, h.into)?);
                let live = a.id != b.id && [a, b].iter().all(|p| !p.excluded && alive(p));
                let fresh = !refused.contains(&(a.id, b.id));
                (live && fresh && pairs.insert((a.id, b.id)) && !pairs.contains(&(b.id, a.id)))
                    .then(|| HintView {
                        from: a.id,
                        from_name: a.name.clone(),
                        into: b.id,
                        into_name: b.name.clone(),
                        reason: h.reason.clone(),
                    })
            })
            .collect();
    Ok(DossierView {
        ready: !project.dossier_state()?.0.is_empty(),
        people: views,
        hints,
    })
}

/// 当前生效的条目（已并走的取它并进的那个）。
fn live(project: &Project, id: i64) -> Result<Person, ProjectError> {
    let people = project.people()?;
    root(&by_id(&people), id)
        .cloned()
        .ok_or_else(|| ProjectError::Invalid("找不到这个人，请刷新角色档案".into()))
}

pub fn rename_person(project: &Project, id: i64, name: &str) -> Result<PersonRename, ProjectError> {
    let p = live(project, id)?;
    let narrators: Vec<String> = project
        .characters()?
        .into_iter()
        .filter(|c| c.is_narrator)
        .map(|c| c.name)
        .collect();
    let name = crate::apply::check_name_text(&narrators, name)?;
    if name == p.name {
        return Ok(PersonRename::Renamed);
    }
    // 也核对本次任务里各章新发现的人
    let cast = ReviewCast::load(project)?;
    let mine = |e: &crate::RosterEntry| {
        e.person_id == Some(p.id) || (p.character_id.is_some() && e.existing_id == p.character_id)
    };
    let taken = cast
        .roster
        .entries()
        .iter()
        .find(|e| !mine(e) && crate::apply::goes_by(&e.name, &e.aliases, name));
    if let Some(e) = taken {
        return Ok(PersonRename::Taken {
            person_id: e.person_id,
            name: crate::display_name(&e.name).to_owned(),
        });
    }
    let mut next = p.clone();
    next.aliases.retain(|a| a != name);
    if !next.aliases.contains(&p.name) {
        next.aliases.push(p.name.clone());
    }
    next.name = name.to_owned();
    save(project, next)?;
    Ok(PersonRename::Renamed)
}

pub fn set_person_traits(
    project: &Project,
    id: i64,
    gender: Gender,
    age: AgeGroup,
) -> Result<(), ProjectError> {
    let p = live(project, id)?;
    save(project, Person { gender, age, ..p })
}

/// 用户改过：记住，并在没有任务时写进工程。
fn save(project: &Project, p: Person) -> Result<(), ProjectError> {
    let next = Person {
        locked: true,
        pending: p.character_id.is_some(),
        ..p
    };
    project.write_people(&[next])?;
    sync(project, PersonSource::Project)
}

/// 把 `from` 并进 `into`，保留 `into` 的名字。`fallback` 是全书没设声音时用的默认声音。
/// 返回工程里没能同时合并的个数（范围太大、无法撤销）。
pub fn merge_people(
    project: &Project,
    from: i64,
    into: i64,
    fallback: &str,
) -> Result<u32, ProjectError> {
    let (from, into) = (live(project, from)?, live(project, into)?);
    if from.id == into.id {
        return Ok(0);
    }
    if from.excluded || into.excluded {
        return Err(ProjectError::Invalid(
            "标记为“不是一个人”的不能合并，请先取消标记".into(),
        ));
    }
    let next_into = Person {
        kind: PersonKind::Person,
        locked: true,
        ..into.clone()
    };
    // from 的工程角色先留在它自己身上，没有任务时才合并或移交，这之前拆开能原样还原
    let next_from = Person {
        merged_into: Some(into.id),
        pending: from.character_id.is_some(),
        locked: true,
        ..from
    };
    project.write_people(&[next_from, next_into])?;
    let left = merge_characters(project, fallback)?;
    sync(project, PersonSource::Project)?;
    Ok(left)
}

/// 拆开并进来的条目。返回已判给这个人、可能要重选的章。
pub fn split_person(project: &Project, id: i64) -> Result<Vec<i64>, ProjectError> {
    let people = project.people()?;
    let ids = by_id(&people);
    let (Some(p), Some(from)) = (ids.get(&id), root(&ids, id)) else {
        return Err(ProjectError::Invalid("找不到这个人，请刷新角色档案".into()));
    };
    if p.id == from.id {
        return Ok(Vec::new());
    }
    let affected = affected(project, &people, from)?;
    // 合并前改过、还没写进工程的名字和性别年龄继续等着写
    let characters = project.characters()?;
    let role = p
        .character_id
        .and_then(|id| characters.iter().find(|c| c.id == id));
    let unsaved = role.is_some_and(|c| (&c.name, c.gender, c.age) != (&p.name, p.gender, p.age));
    project.write_people(&[Person {
        merged_into: None,
        pending: unsaved,
        locked: true,
        ..(*p).clone()
    }])?;
    project.set_person_hint(&PersonHint {
        from: p.id,
        into: from.id,
        reason: String::new(),
        dismissed: true,
    })?;
    Ok(affected)
}

/// 标记或取消“不是一个人”。标记后新台词不再归它，已有的台词保留；返回可能要重选的章。
pub fn mark_person(
    project: &Project,
    id: i64,
    not_a_person: bool,
) -> Result<Vec<i64>, ProjectError> {
    let p = live(project, id)?;
    let people = project.people()?;
    let chapters = affected(project, &people, &p)?;
    project.write_people(&[Person {
        excluded: not_a_person,
        // 用户说它是一个人，就不再提示
        kind: if not_a_person {
            p.kind
        } else {
            PersonKind::Person
        },
        locked: true,
        ..p
    }])?;
    Ok(if not_a_person { chapters } else { Vec::new() })
}

/// 台词判给这个人（含并进来的条目）的章。
fn affected(project: &Project, people: &[Person], p: &Person) -> Result<Vec<i64>, ProjectError> {
    let ids = by_id(people);
    let members = || {
        people
            .iter()
            .filter(|k| root(&ids, k.id).is_some_and(|r| r.id == p.id))
    };
    let family: Vec<i64> = members().map(|k| k.id).collect();
    let characters: Vec<i64> = members().filter_map(|k| k.character_id).collect();
    project.chapters_of_people(&family, &characters)
}

/// “不是同一人”。
pub fn dismiss_person_hint(project: &Project, from: i64, into: i64) -> Result<(), ProjectError> {
    project.set_person_hint(&PersonHint {
        from,
        into,
        reason: String::new(),
        dismissed: true,
    })
}

/// 选角应用或放弃后，把任务期间的修改写进工程。返回没能合并的角色个数。
pub fn settle_people(project: &Project, fallback: &str) -> Result<u32, ProjectError> {
    if !idle(project)? {
        return Ok(0);
    }
    let left = merge_characters(project, fallback)?;
    sync(project, PersonSource::Chapter)?;
    Ok(left)
}
