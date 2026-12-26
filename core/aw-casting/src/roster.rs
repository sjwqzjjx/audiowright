// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色表与合并（设计 §3.3）：名字或任一别名规范化后相同即同一角色；
//! 子串关系、LLM 给出的互为别名只作为合并建议进审核，不自动合并。

use aw_project::{AgeGroup, Gender};

mod generic;
mod identity;
pub(crate) use generic::{is_contextual, traits_of, unnamed_words};
pub use identity::IdentityEvidence;

/// 一个角色。`existing_id` 是项目里已有角色的 id（新发现的为空）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub existing_id: Option<i64>,
    pub first_seen_segment: Option<i64>,
    /// 档案条目编号（章内新发现的为空）。
    pub person_id: Option<i64>,
}

impl RosterEntry {
    fn keys(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once(&self.name)
            .chain(&self.aliases)
            .map(|s| normalize_name(s))
            .filter(|k| !k.is_empty())
    }
}

/// 字母、数字连着的写法只认整个：“18号”里没有“8号”，“十三号”里没有“三号”。
pub(crate) fn whole_word(text: &str, start: usize, end: usize) -> bool {
    let ascii = |c: char| c.is_ascii_alphanumeric();
    let number = |c: char| "零〇一二三四五六七八九十百".contains(c);
    let joined = |at: usize| {
        let (Some(a), Some(b)) = (text[..at].chars().next_back(), text[at..].chars().next()) else {
            return false;
        };
        ascii(a) && ascii(b)
    };
    let head = &text[start..end];
    // 只有“三号”这样以数开头的编号才看前面的数，“一心”“百里”不算
    let numbered = head.contains(['号', '號']) && head.starts_with(number);
    !(joined(start)
        || joined(end)
        || numbered && text[..start].ends_with(|c| number(c) || c == '第'))
}

/// `name` 作为完整的写法出现在 `text` 里。
pub(crate) fn occurs(text: &str, name: &str) -> bool {
    !name.is_empty()
        && text
            .match_indices(name)
            .any(|(i, _)| whole_word(text, i, i + name.len()))
}

/// 规范化：全角转半角、去空白和句点、小写。
pub fn normalize_name(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .filter(|c| !c.is_whitespace() && *c != '.' && *c != '\u{3000}')
        .flat_map(char::to_lowercase)
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct Roster {
    entries: Vec<RosterEntry>,
    evidence: Vec<IdentityEvidence>,
    /// 章 → 该章证据在 `evidence` 里的下标（按加入顺序），避免每批扫描全书证据。
    evidence_by_chapter: std::collections::HashMap<i64, Vec<usize>>,
    pub(crate) last_review: Option<(i64, u32, usize)>,
    /// 上次复核因临时故障（超时、限流、断线、服务不可用、取消）没有结果：同一批重跑时还能再自动复核一次。
    pub(crate) review_transient: bool,
    pub(crate) review_records: Vec<crate::scene::LocalReview>,
    /// 按句子 ID 保存前一批有依据的判断。续跑没有前文时回到完整两步。
    pub(crate) previous: Vec<(i64, String)>,
    /// LLM 给出的互为别名（from, into）。
    mutual: Vec<(String, String)>,
    /// 档案判为称谓或一类人的词（规范化），与内置泛称同样处理。
    groups: std::sync::Arc<std::collections::HashSet<String>>,
    /// 只在本章指某人的称呼：（规范化的称呼，角色名）。
    locals: Vec<(String, String)>,
    /// 名单来自整理过的全书档案：默认一次判定，不必每批先找新角色。
    pub(crate) informed: bool,
    /// 本章提到每个角色的次数，挑相关的人时用。
    pub(crate) here: std::collections::HashMap<String, usize>,
}

impl Roster {
    /// 用已有角色（项目里的 + 草稿里的）初始化。同名条目合并。
    pub fn new(entries: Vec<RosterEntry>) -> Self {
        let mut r = Self::default();
        for e in entries {
            r.merge_one(e);
        }
        r.mutual.clear();
        r
    }

    /// 档案判为一类人的词也只在当场有效。
    pub(crate) fn with_groups(mut self, groups: std::collections::HashSet<String>) -> Self {
        self.groups = std::sync::Arc::new(groups);
        self
    }

    pub(crate) fn groups(&self) -> impl Iterator<Item = &String> {
        self.groups.iter()
    }

    /// 某一章的角色表：限定在本章的称呼记作那个人的别名，但不会存成全书别名。
    pub(crate) fn for_chapter(&self, locals: &[(String, String)], text: &str) -> Self {
        let mut roster = self.clone();
        for (surface, name) in locals {
            if let Some(e) = roster.entries.iter_mut().find(|e| e.name == *name) {
                e.aliases.push(surface.clone());
                roster.locals.push((normalize_name(surface), name.clone()));
            }
        }
        let text = crate::scene::recall_key(text);
        roster.here = roster
            .entries
            .iter()
            .filter_map(|e| {
                let n = std::iter::once(&e.name)
                    .chain(&e.aliases)
                    .map(|n| text.matches(&crate::scene::recall_key(n)).count())
                    .max()?;
                (n > 0).then(|| (e.name.clone(), n))
            })
            .collect();
        roster
    }

    /// 只在当场有效的称呼：内置泛称，或档案判为一类人的词。
    pub(crate) fn is_local(&self, name: &str) -> bool {
        let key = normalize_name(name);
        let (label, stem) = generic::stem(&key);
        is_contextual(name) || self.groups.contains(label) || self.groups.contains(stem)
    }

    /// 限定在本章的称呼指谁。
    pub(crate) fn local_owner(&self, surface: &str) -> Option<&str> {
        let key = normalize_name(surface);
        self.locals
            .iter()
            .find(|(s, _)| *s == key)
            .map(|(_, name)| name.as_str())
    }

    /// 审核时按书中顺序并入各章新发现的人：同名即同一人；写法是前 `settled` 个（档案和工程里的人）
    /// 的别名时归那个人；其余相似的只给合并建议。
    pub(crate) fn absorb(&mut self, mut e: RosterEntry, settled: usize) {
        let key = normalize_name(&e.name);
        let named = |r: &Self, k: &str| {
            let mut hits =
                (0..r.entries.len()).filter(|&i| normalize_name(&r.entries[i].name) == k);
            hits.next().filter(|_| hits.next().is_none())
        };
        let target = named(self, &key).or_else(|| {
            let mut hits = (0..settled).filter(|&i| self.entries[i].keys().any(|k| k == key));
            hits.next().filter(|_| hits.next().is_none())
        });
        let mut aliases = Vec::new();
        for alias in std::mem::take(&mut e.aliases) {
            let k = normalize_name(&alias);
            if self.is_local(&alias) || k == key {
                continue;
            }
            let other = (0..self.entries.len())
                .filter(|i| Some(*i) != target)
                .find(|&i| self.entries[i].keys().any(|x| x == k));
            match other {
                Some(i) => {
                    let into = self.entries[i].name.clone();
                    let from = target.map_or(&e.name, |t| &self.entries[t].name).clone();
                    if !self.mutual.contains(&(into.clone(), from.clone())) {
                        self.suggest(&from, &into);
                    }
                }
                None => aliases.push(alias),
            }
        }
        e.aliases = aliases;
        match target {
            Some(i) => self.fill(i, e, &[]),
            None => {
                let other = self
                    .entries
                    .iter()
                    .find(|o| !self.is_local(&e.name) && o.keys().any(|k| k == key))
                    .map(|o| o.name.clone());
                if let Some(into) = other {
                    self.suggest(&e.name, &into);
                }
                self.entries.push(e);
            }
        }
    }

    /// LLM 给出的互为别名 (from, into)。
    pub fn mutual(&self) -> &[(String, String)] {
        &self.mutual
    }

    /// 从库里读回的互为别名（两边都要在角色表里，否则丢弃）。
    pub fn restore_mutual(&mut self, pairs: impl IntoIterator<Item = (String, String)>) {
        for pair in pairs {
            let known = |n: &str| self.entries.iter().any(|e| e.name == n);
            if pair.0 != pair.1 && known(&pair.0) && known(&pair.1) && !self.mutual.contains(&pair)
            {
                self.mutual.push(pair);
            }
        }
    }

    pub fn entries(&self) -> &[RosterEntry] {
        &self.entries
    }

    /// 并入第 1 步给出的角色：命中已有条目就并别名、补全性别年龄描述，否则新增。
    ///
    /// Ruling：同一批里多人共用的别名（“sister”“老板”）先去掉；合并只看“名字对名字或名字对别名”，
    /// 两条只有别名重叠的不合并——通用称呼会把不同角色并成一个。
    pub fn merge_step1(&mut self, found: Vec<RosterEntry>) {
        let mut count: std::collections::HashMap<String, usize> = Default::default();
        for f in &found {
            let keys: std::collections::HashSet<String> = f.keys().collect();
            for k in keys {
                *count.entry(k).or_default() += 1;
            }
        }
        for mut f in found {
            f.aliases
                .retain(|a| count.get(&normalize_name(a)).copied().unwrap_or(0) <= 1);
            self.merge_one(f);
        }
    }

    fn merge_one(&mut self, mut f: RosterEntry) {
        // 亲属称呼和职务随场景改变，不能作为跨场自动合并的证据。
        let recall = crate::scene::recall_key(&f.name);
        f.aliases
            .retain(|a| !self.is_local(a) && crate::scene::recall_key(a) != recall);
        let keys: Vec<String> = f.keys().collect();
        let fname = normalize_name(&f.name);
        // 局部称呼指向已有本名时仅保留人工合并建议，不把称呼写进任一身份。
        if self.is_local(&f.name) {
            for e in &self.entries {
                if keys.iter().skip(1).any(|k| *k == normalize_name(&e.name)) {
                    let pair = (f.name.clone(), e.name.clone());
                    if !self.mutual.contains(&pair) {
                        self.mutual.push(pair);
                    }
                }
            }
            f.aliases.clear();
        }
        let hits: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                if let (Some(a), Some(b)) = (e.existing_id, f.existing_id) {
                    return a == b;
                }
                let ename = normalize_name(&e.name);
                ename == fname
                    || (!self.is_local(&f.name)
                        && !self.is_local(&e.name)
                        && (e.keys().any(|k| k == fname) || keys.contains(&ename)))
            })
            .collect();
        // 两个永久身份共享同名，文本名称不足以选定其中一个。
        if hits
            .iter()
            .filter(|&&i| normalize_name(&self.entries[i].name) == fname)
            .count()
            > 1
        {
            return;
        }
        if hits.len() > 1
            && !hits
                .iter()
                .any(|&i| normalize_name(&self.entries[i].name) == fname)
        {
            let mut separate = f;
            for i in hits {
                self.mutual
                    .push((separate.name.clone(), self.entries[i].name.clone()));
            }
            separate.aliases.clear();
            self.entries.push(separate);
            return;
        }
        let Some(&first) = hits.first() else {
            self.entries.push(f);
            return;
        };
        // 优先并进名字相同的那条
        let target = hits
            .iter()
            .copied()
            .find(|&i| normalize_name(&self.entries[i].name) == normalize_name(&f.name))
            .unwrap_or(first);
        for &other in hits.iter().filter(|&&i| i != target) {
            let pair = (
                self.entries[other].name.clone(),
                self.entries[target].name.clone(),
            );
            if !self.mutual.contains(&pair) {
                self.mutual.push(pair);
            }
        }
        let taken: Vec<String> = hits
            .iter()
            .filter(|&&i| i != target)
            .flat_map(|&i| self.entries[i].keys().collect::<Vec<_>>())
            .collect();
        self.fill(target, f, &taken);
    }

    /// 把 `f` 的名字、别名并进第 `target` 条，性别、年龄、描述只补空。
    fn fill(&mut self, target: usize, f: RosterEntry, taken: &[String]) {
        let t = &mut self.entries[target];
        for alias in std::iter::once(f.name).chain(f.aliases) {
            let k = normalize_name(&alias);
            if k.is_empty() || taken.contains(&k) || t.keys().any(|x| x == k) {
                continue;
            }
            t.aliases.push(alias);
        }
        if t.gender == Gender::Unknown {
            t.gender = f.gender;
        }
        if t.age == AgeGroup::Unknown {
            t.age = f.age;
        }
        if t.description.is_empty() {
            t.description = f.description;
        }
        if t.first_seen_segment.is_none() {
            t.first_seen_segment = f.first_seen_segment;
        }
    }

    /// 按名字或别名找角色。
    pub fn resolve(&self, name: &str) -> Option<&RosterEntry> {
        let k = normalize_name(name);
        if k.is_empty() {
            return None;
        }
        if let Some(owner) = self.local_owner(name) {
            return self.entries.iter().find(|e| e.name == owner);
        }
        let mut exact = self.entries.iter().filter(|e| normalize_name(&e.name) == k);
        if let Some(e) = exact.next() {
            return exact.next().is_none().then_some(e);
        }
        // 别名只在唯一对应一个角色时才算
        let mut hits = self.entries.iter().filter(|e| e.keys().any(|x| x == k));
        match (hits.next(), hits.next()) {
            (Some(e), None) => Some(e),
            _ => None,
        }
    }

    /// 给 LLM 看的已知角色（最多 `limit` 个，按加入顺序）。
    pub fn prompt_view(&self, limit: usize) -> Vec<&RosterEntry> {
        self.entries.iter().take(limit).collect()
    }

    /// 合并建议 (from, into)：一个名字是另一个的子串（至少 2 个字符），或 LLM 给出互为别名。
    pub fn merge_suggestions(&self) -> Vec<(String, String)> {
        let mut out = self.mutual.clone();
        // 先规范化一次，避免几百人两两比较时反复分配
        let keys: Vec<Option<String>> = self
            .entries
            .iter()
            .map(|e| (!self.is_local(&e.name)).then(|| normalize_name(&e.name)))
            .collect();
        for (a, ka) in self.entries.iter().zip(&keys) {
            let Some(ka) = ka.as_ref().filter(|k| k.chars().count() >= 2) else {
                continue;
            };
            for (b, kb) in self.entries.iter().zip(&keys) {
                if kb
                    .as_ref()
                    .is_some_and(|kb| ka != kb && kb.contains(ka.as_str()))
                {
                    let pair = (a.name.clone(), b.name.clone());
                    if !out.contains(&pair) {
                        out.push(pair);
                    }
                }
            }
        }
        out
    }
}

/// 局部称谓的内部区分键带“〔章-批〕”后缀；界面和工程里只显示称谓本身。
pub fn display_name(key: &str) -> &str {
    let numbered = |s: &str| {
        s.strip_suffix('〕')
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(a, b)| {
                [a, b]
                    .iter()
                    .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            })
    };
    key.split_once('〔')
        .filter(|(_, rest)| numbered(rest))
        .map_or(key, |(name, _)| name)
}
