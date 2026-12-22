// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色表与合并（设计 §3.3）：名字或任一别名规范化后相同即同一角色；
//! 子串关系、LLM 给出的互为别名只作为合并建议进审核，不自动合并。

use aw_project::{AgeGroup, Gender};

mod identity;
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
}

impl RosterEntry {
    fn keys(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once(&self.name)
            .chain(&self.aliases)
            .map(|s| normalize_name(s))
            .filter(|k| !k.is_empty())
    }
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
            .retain(|a| !is_contextual(a) && crate::scene::recall_key(a) != recall);
        let keys: Vec<String> = f.keys().collect();
        let fname = normalize_name(&f.name);
        // 局部称呼指向已有本名时仅保留人工合并建议，不把称呼写进任一身份。
        if is_contextual(&f.name) {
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
                    || (!is_contextual(&f.name)
                        && !is_contextual(&e.name)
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
        for a in &self.entries {
            for b in &self.entries {
                let (ka, kb) = (normalize_name(&a.name), normalize_name(&b.name));
                if ka != kb
                    && ka.chars().count() >= 2
                    && kb.contains(&ka)
                    && !is_contextual(&a.name)
                    && !is_contextual(&b.name)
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
    key.split_once('〔')
        .filter(|(name, rest)| rest.ends_with('〕') && is_contextual(name))
        .map_or(key, |(name, _)| name)
}

pub(crate) fn is_contextual(s: &str) -> bool {
    let key = normalize_name(s);
    let label = key.split_once("〔").map_or(key.as_str(), |(name, _)| name);
    let stem = label.trim_end_matches(|c: char| {
        c.is_ascii_digit() || "#一二三四五六七八九十甲乙丙丁".contains(c)
    });
    if [
        "匿名",
        "无名",
        "無名",
        "陌生人",
        "匿名者",
        "说话人",
        "說話人",
        "speaker",
        "anonymous",
        "stranger",
        "unnamed",
    ]
    .contains(&stem)
    {
        return true;
    }
    matches!(
        label,
        "他" | "她"
            | "我"
            | "你"
            | "师父"
            | "師父"
            | "老师"
            | "老師"
            | "大王"
            | "老板"
            | "老闆"
            | "夫人"
            | "大人"
            | "先生"
            | "父亲"
            | "父親"
            | "母亲"
            | "母親"
            | "哥哥"
            | "姐姐"
            | "妹妹"
            | "弟弟"
            | "老爷"
            | "老爺"
            | "he"
            | "she"
            | "i"
            | "you"
            | "hiswife"
            | "herhusband"
            | "hermother"
            | "herfather"
            | "hisfather"
            | "hismother"
            | "mydear"
            | "theman"
            | "thewoman"
            | "sister"
            | "brother"
            | "sir"
            | "师傅"
            | "師傅"
            | "父王"
            | "师兄"
            | "師兄"
            | "师弟"
            | "師弟"
            | "师姐"
            | "師姐"
            | "掌柜"
            | "掌櫃"
            | "爸"
            | "妈"
            | "媽"
            | "妈妈"
            | "媽媽"
            | "爸爸"
            | "husband"
            | "wife"
            | "mywife"
            | "myhusband"
            | "theking"
            | "master"
    )
}
