// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 由角色档案和工程角色得到角色表。逐章判定用干净的副本，各章互不影响；
//! 审核时再按书中顺序并入各章新发现的人。

use std::collections::{HashMap, HashSet};

use aw_project::{
    AgeGroup, CharacterInfo, DraftLine, Gender, Person, PersonKind, Project, ProjectError,
};

use crate::job::cache::digest;
use crate::{Roster, RosterEntry, normalize_name};

/// 沿“并进”找到最终条目（防环）。
pub(crate) fn root<'a>(people: &HashMap<i64, &'a Person>, id: i64) -> Option<&'a Person> {
    let mut at = *people.get(&id)?;
    for _ in 0..people.len() {
        match at.merged_into.and_then(|i| people.get(&i)) {
            Some(next) => at = next,
            None => break,
        }
    }
    Some(at)
}

pub(crate) fn by_id(people: &[Person]) -> HashMap<i64, &Person> {
    people.iter().map(|p| (p.id, p)).collect()
}

/// 任务期间不变的一份快照。
pub(crate) struct Cast {
    /// 逐章判定用的角色表。
    base: Roster,
    /// 审核用：还包括用户标记“不是一个人”的条目，已判给它们的台词保留。
    all: Roster,
    /// 章 → 限定称呼（称呼，角色名）。
    locals: HashMap<i64, Vec<(String, String)>>,
    /// 档案编号 → 角色名。
    names: HashMap<i64, String>,
    /// 整理档案时看过的人（角色名）。
    judged: HashSet<String>,
    /// 内容摘要。没判完的章据此发现档案变过。
    pub digest: String,
}

struct Draft {
    entry: RosterEntry,
    /// 用户标记“不是一个人”。
    excluded: bool,
    /// 名字来自用户或工程，别的条目不能拿它当别名。
    fixed: bool,
    /// 像“执法者”那样的一类人，用户没确认过。
    group: bool,
}

impl Cast {
    pub fn load(project: &Project) -> Result<Self, ProjectError> {
        Ok(Self::build(
            project.characters()?,
            &project.people()?,
            project
                .person_locals()?
                .into_iter()
                .map(|l| (l.chapter_id, l.person_id, l.surface))
                .collect(),
        ))
    }

    fn build(
        characters: Vec<CharacterInfo>,
        people: &[Person],
        locals: Vec<(i64, i64, String)>,
    ) -> Self {
        let ids = by_id(people);
        let mut kids: HashMap<i64, Vec<&Person>> = HashMap::new();
        for p in people.iter().filter(|p| p.merged_into.is_some()) {
            if let Some(r) = root(&ids, p.id).filter(|r| r.id != p.id) {
                kids.entry(r.id).or_default().push(p);
            }
        }
        let linked: HashMap<i64, &Person> = people
            .iter()
            .filter_map(|p| Some((p.character_id?, p)))
            .collect();
        let names_of = |p: &Person| {
            let own = p.aliases.iter().cloned();
            let merged = kids.get(&p.id).into_iter().flatten();
            own.chain(merged.flat_map(|k| std::iter::once(&k.name).chain(&k.aliases).cloned()))
                .collect::<Vec<_>>()
        };
        let mut drafts: Vec<Draft> = Vec::new();
        let mut seated = HashSet::new();
        // 并走的角色，名字归最终条目
        let mut absorbed: HashMap<i64, Vec<String>> = HashMap::new();
        for c in characters.iter().filter(|c| !c.is_narrator) {
            let Some(p) = linked.get(&c.id).and_then(|p| root(&ids, p.id)) else {
                drafts.push(from_character(c, None, Vec::new()));
                continue;
            };
            if p.character_id.is_some_and(|id| id != c.id) || !seated.insert(p.id) {
                absorbed
                    .entry(p.id)
                    .or_default()
                    .extend(std::iter::once(&c.name).chain(&c.aliases).cloned());
                continue;
            }
            drafts.push(from_character(c, Some(p), names_of(p)));
        }
        for p in people {
            if p.merged_into.is_some() || seated.contains(&p.id) || p.character_id.is_some() {
                continue;
            }
            if p.kind != PersonKind::Person && !p.excluded {
                continue;
            }
            drafts.push(Draft {
                entry: RosterEntry {
                    name: p.name.clone(),
                    aliases: names_of(p),
                    gender: p.gender,
                    age: p.age,
                    description: p.description.clone(),
                    existing_id: None,
                    first_seen_segment: p.evidence_segment,
                    person_id: Some(p.id),
                },
                excluded: p.excluded,
                fixed: p.locked,
                group: false,
            });
        }
        for d in &mut drafts {
            if let Some(more) = d.entry.person_id.and_then(|id| absorbed.remove(&id)) {
                d.entry.aliases.extend(more);
            }
        }
        settle_aliases(&mut drafts);

        // 已认出“方块10”“方块J”时，“方块”只是牌名的前半截，不是一类人；
        // 留着它会把“方块10”当成“某个方块”
        let named: Vec<String> = people
            .iter()
            .filter(|p| p.kind == PersonKind::Person && !p.excluded)
            .flat_map(|p| std::iter::once(&p.name).chain(&p.aliases))
            .map(|n| normalize_name(n))
            .collect();
        let half = |p: &Person| {
            let key = normalize_name(&p.name);
            let coded = |n: &String| {
                n.strip_prefix(&key).is_some_and(|code| {
                    !code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric())
                })
            };
            !key.is_ascii() && named.iter().any(coded)
        };
        let group =
            |p: &Person| p.kind == PersonKind::Group && p.character_id.is_none() && !half(p);
        let groups: HashSet<String> = people
            .iter()
            .filter(|p| p.excluded || group(p))
            .flat_map(|p| std::iter::once(&p.name).chain(&p.aliases))
            .map(|n| normalize_name(n))
            .collect();
        let entries = |keep: &dyn Fn(&Draft) -> bool| {
            drafts
                .iter()
                .filter(|d| keep(d))
                .map(|d| d.entry.clone())
                .collect::<Vec<_>>()
        };
        let mut base = Roster::new(entries(&|d| !d.excluded)).with_groups(groups.clone());
        base.informed = people
            .iter()
            .any(|p| p.mentions > 0 && p.kind == PersonKind::Person);
        let all = Roster::new(entries(&|_| true)).with_groups(groups);
        let names: HashMap<i64, String> = people
            .iter()
            .filter_map(|p| {
                let r = root(&ids, p.id)?;
                let e = all.entries().iter().find(|e| e.person_id == Some(r.id));
                // 与工程角色同名而并在一起的条目按名字找
                let e = e.or_else(|| all.resolve(&r.name))?;
                Some((p.id, e.name.clone()))
            })
            .collect();
        let judged = people
            .iter()
            .filter(|p| p.mentions > 0)
            .filter_map(|p| names.get(&p.id).cloned())
            .collect();
        let mut by_chapter: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        for (chapter, person, surface) in locals {
            let live = root(&ids, person).is_some_and(|p| !p.excluded);
            if let Some(name) = names.get(&person).filter(|_| live) {
                by_chapter
                    .entry(chapter)
                    .or_default()
                    .push((surface, name.clone()));
            }
        }
        let mut tail: Vec<_> = by_chapter.iter().collect();
        tail.sort();
        let mut words: Vec<_> = base.groups().collect();
        words.sort();
        let digest = digest((format!("{:?}", base.entries()), words, tail));
        Self {
            base,
            all,
            locals: by_chapter,
            names,
            judged,
            digest,
        }
    }

    /// 判某一章用的角色表。`text` 是这一章的正文，用来数每个人出现了几次。
    pub fn chapter(&self, id: i64, text: &str) -> Roster {
        self.base.for_chapter(self.locals_in(id), text)
    }

    /// 这一章的限定称呼（称呼，角色名）。
    pub fn locals_in(&self, id: i64) -> &[(String, String)] {
        self.locals.get(&id).map_or(&[], Vec::as_slice)
    }

    /// 审核用的角色表：再并入各章新发现的人和多出来的别名。
    pub fn review(self, project: &Project) -> Result<ReviewCast, ProjectError> {
        let Self {
            all: mut roster,
            names,
            locals,
            judged,
            ..
        } = self;
        let settled = roster.entries().len();
        let rows = project.casting_draft_characters()?;
        let mut mutual = Vec::new();
        for d in rows {
            let known = d.person_id.and_then(|id| names.get(&id)).cloned();
            let into = d.merge_into.iter().map(|i| (d.name.clone(), i.clone()));
            mutual.extend(into);
            // 工程里原有的角色没有档案编号，按名字对应
            roster.absorb(
                RosterEntry {
                    name: known.unwrap_or(d.name),
                    aliases: d.aliases,
                    gender: d.gender,
                    age: d.age,
                    description: d.description,
                    existing_id: None,
                    first_seen_segment: d.first_seen_segment,
                    person_id: None,
                },
                settled,
            );
        }
        let ids = project.person_hints()?;
        let hints: Vec<(String, String)> = ids
            .iter()
            .filter(|h| !h.dismissed)
            .filter_map(|h| Some((names.get(&h.from)?.clone(), names.get(&h.into)?.clone())))
            .collect();
        let canon = |r: &Roster, n: &str| r.resolve(n).map(|e| e.name.clone());
        let pairs: Vec<_> = mutual
            .into_iter()
            .filter_map(|(a, b)| Some((canon(&roster, &a)?, canon(&roster, &b)?)))
            .chain(hints.iter().cloned())
            .collect();
        roster.restore_mutual(pairs);
        // 用户说过“不是同一人”的，不再建议
        let refused = ids
            .iter()
            .filter(|h| h.dismissed)
            .filter_map(|h| Some((names.get(&h.from)?.clone(), names.get(&h.into)?.clone())))
            .collect();
        let index = NameIndex::new(roster.entries());
        let people = names
            .iter()
            .filter_map(|(id, n)| Some((*id, *index.exact.get(n)?)))
            .collect();
        Ok(ReviewCast {
            index,
            people,
            roster,
            locals,
            refused,
            judged,
        })
    }
}

fn from_character(c: &CharacterInfo, p: Option<&Person>, more: Vec<String>) -> Draft {
    // 用户在任务期间改的名字、并进的那个人的名字还没写进工程，界面和新台词先用新名字
    let pending = p.filter(|p| p.pending || p.character_id != Some(c.id));
    let name = pending.map_or(&c.name, |p| &p.name).clone();
    let mut aliases = c.aliases.clone();
    aliases.extend(pending.map(|_| c.name.clone()));
    aliases.extend(more);
    let gender = |g: Option<Gender>| g.filter(|g| *g != Gender::Unknown);
    let age = |a: Option<AgeGroup>| a.filter(|a| *a != AgeGroup::Unknown);
    Draft {
        entry: RosterEntry {
            name,
            aliases,
            gender: gender(pending.map(|p| p.gender))
                .or(gender(Some(c.gender)))
                .or(gender(p.map(|p| p.gender)))
                .unwrap_or(Gender::Unknown),
            age: age(pending.map(|p| p.age))
                .or(age(Some(c.age)))
                .or(age(p.map(|p| p.age)))
                .unwrap_or(AgeGroup::Unknown),
            description: match p {
                Some(p) if c.description.is_empty() => p.description.clone(),
                _ => c.description.clone(),
            },
            existing_id: Some(c.id),
            first_seen_segment: None,
            person_id: p.map(|p| p.id),
        },
        excluded: p.is_some_and(|p| p.excluded),
        fixed: true,
        group: p.is_some_and(|p| p.kind == PersonKind::Group && !p.locked),
    }
}

/// 一个写法只能指一个人：是别人的名字，或几个人都有的别名，对谁都不生效。
fn settle_aliases(drafts: &mut Vec<Draft>) {
    // 名字已是工程角色别名的 AI 条目并进那个角色（工程优先于 AI）
    let taken: HashSet<String> = drafts
        .iter()
        .filter(|d| d.entry.existing_id.is_some() && !d.group)
        .flat_map(|d| d.entry.aliases.iter().map(|a| normalize_name(a)))
        .collect();
    drafts.retain(|d| d.fixed || !taken.contains(&normalize_name(&d.entry.name)));
    let owners: HashSet<String> = drafts
        .iter()
        .map(|d| normalize_name(&d.entry.name))
        .collect();
    let mut claims: HashMap<String, usize> = HashMap::new();
    for d in drafts.iter_mut() {
        let own = normalize_name(&d.entry.name);
        let mut seen = HashSet::from([own.clone()]);
        d.entry.aliases.retain(|a| {
            let k = normalize_name(a);
            !k.is_empty() && !owners.contains(&k) && seen.insert(k)
        });
        for a in &d.entry.aliases {
            *claims.entry(normalize_name(a)).or_default() += 1;
        }
    }
    for d in drafts.iter_mut() {
        d.entry
            .aliases
            .retain(|a| claims.get(&normalize_name(a)) == Some(&1));
    }
}

/// 名字 → 条目下标，规则与 `Roster::resolve` 相同。
/// 审核要逐句查全书几万句，不能每句都把上千个角色从头比一遍。
struct NameIndex {
    /// 原样的名字。
    exact: HashMap<String, usize>,
    /// 规范化的名字；几个条目同名时为空。
    names: HashMap<String, Option<usize>>,
    /// 规范化的名字和别名；对应几个条目时为空。
    keys: HashMap<String, Option<usize>>,
}

impl NameIndex {
    fn new(entries: &[RosterEntry]) -> Self {
        let mut index = Self {
            exact: HashMap::new(),
            names: HashMap::new(),
            keys: HashMap::new(),
        };
        for (i, e) in entries.iter().enumerate() {
            index.exact.entry(e.name.clone()).or_insert(i);
            index
                .names
                .entry(normalize_name(&e.name))
                .and_modify(|n| *n = None)
                .or_insert(Some(i));
            let own: HashSet<String> = std::iter::once(&e.name)
                .chain(&e.aliases)
                .map(|n| normalize_name(n))
                .collect();
            for k in own {
                index
                    .keys
                    .entry(k)
                    .and_modify(|n| *n = None)
                    .or_insert(Some(i));
            }
        }
        index
    }

    fn find(&self, name: &str) -> Option<usize> {
        let k = normalize_name(name);
        if k.is_empty() {
            return None;
        }
        *self.names.get(&k).or_else(|| self.keys.get(&k))?
    }
}

/// 审核用的角色表，以及“草稿 → 角色”的对应。
pub(crate) struct ReviewCast {
    /// 建好后不再改：`index` 和 `people` 记的是它的下标。
    pub roster: Roster,
    index: NameIndex,
    /// 档案编号 → 条目下标。
    people: HashMap<i64, usize>,
    locals: HashMap<i64, Vec<(String, String)>>,
    refused: HashSet<(String, String)>,
    /// 整理档案时看过的人（角色名）。
    judged: HashSet<String>,
}

impl ReviewCast {
    pub fn load(project: &Project) -> Result<Self, ProjectError> {
        Cast::load(project)?.review(project)
    }

    /// 这一句判给谁。先按档案编号，改名、合并后仍跟着这个人。
    pub fn speaker(&self, d: &DraftLine) -> Option<&RosterEntry> {
        let by_id = d.person_id.and_then(|id| self.people.get(&id));
        by_id
            .map(|&i| &self.roster.entries()[i])
            .or_else(|| self.resolve(d.speaker_name.as_deref()?))
    }

    /// 与 `Roster::resolve` 结果相同，不随角色数变慢。
    pub fn resolve(&self, name: &str) -> Option<&RosterEntry> {
        self.index.find(name).map(|i| &self.roster.entries()[i])
    }

    pub fn locals_in(&self, chapter: i64) -> &[(String, String)] {
        self.locals.get(&chapter).map_or(&[], Vec::as_slice)
    }

    /// 两个人整理档案时都看过，仍是两个人：证据不够或 AI 认为不是同一人，只能由用户逐个合并。
    pub fn is_doubtful(&self, (a, b): &(String, String)) -> bool {
        self.judged.contains(a) && self.judged.contains(b)
    }

    pub fn merge_suggestions(&self) -> Vec<(String, String)> {
        let refused = |a: &String, b: &String| {
            self.refused.contains(&(a.clone(), b.clone()))
                || self.refused.contains(&(b.clone(), a.clone()))
        };
        self.roster
            .merge_suggestions()
            .into_iter()
            .filter(|(a, b)| !refused(a, b))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, aliases: &[&str]) -> RosterEntry {
        RosterEntry {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            gender: Gender::Unknown,
            age: AgeGroup::Unknown,
            description: String::new(),
            existing_id: None,
            first_seen_segment: None,
            person_id: None,
        }
    }

    fn person(id: i64, name: &str, kind: PersonKind) -> Person {
        Person {
            id,
            name: name.into(),
            kind,
            aliases: Vec::new(),
            gender: Gender::Unknown,
            age: AgeGroup::Unknown,
            description: String::new(),
            source: aw_project::PersonSource::Ai,
            mentions: 9,
            chapter_count: 1,
            first_chapter: None,
            evidence_segment: None,
            character_id: None,
            merged_into: None,
            locked: false,
            excluded: false,
            pending: false,
        }
    }

    /// 索引只是更快，结果必须和逐个比较一样：重名、共用别名、全角、空名都算。
    #[test]
    fn index_answers_like_the_roster() {
        let roster = Roster::new(vec![
            entry("陈伶", &["阿伶", "三弟"]),
            entry("韩蒙", &["三弟", "韩 长官"]),
            entry("局长〔1-0〕", &[]),
            entry("８号", &["江勤", "江勤"]),
            entry("王哥", &["陈伶"]),
            entry("K", &[]),
            entry("ｋ", &["老K"]),
        ]);
        let index = NameIndex::new(roster.entries());
        for name in [
            "陈伶",
            "阿伶",
            "三弟",
            "韩长官",
            "局长",
            "局长〔1-0〕",
            "8号",
            "江勤",
            "王哥",
            "k",
            "老k",
            "",
            " ",
            "没有这人",
        ] {
            let quick = index.find(name).map(|i| &roster.entries()[i]);
            assert_eq!(quick, roster.resolve(name), "{name}");
        }
    }

    #[test]
    fn half_of_a_code_name_is_not_a_group() {
        use PersonKind::{Group, Person as One};
        let people = [
            person(1, "方块", Group),
            person(2, "方块10", One),
            person(3, "警员", Group),
            person(4, "警员老李", One),
        ];
        let cast = Cast::build(Vec::new(), &people, Vec::new());
        for name in ["方块10", "方块J"] {
            assert!(!cast.base.is_local(name), "{name}");
        }
        for name in ["警员", "警员1"] {
            assert!(cast.base.is_local(name), "{name}");
        }
    }
}
