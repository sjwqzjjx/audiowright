// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 原文证据只记录位置与称呼。关系、匿名编号和繁简近似都不能直接改写永久身份。

use super::{Roster, RosterEntry, is_contextual, normalize_name};
use crate::{Batch, LineKind, prompt::is_reserved_name};
use aw_text::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityRelation {
    Name,
    Alias,
    Local,
    PossibleReveal,
    /// 繁简近似只供检索。
    Variant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityEvidence {
    pub chapter_id: i64,
    pub batch_no: u32,
    pub line_index: usize,
    pub segment_ids: Vec<i64>,
    pub character_id: Option<i64>,
    pub canonical: String,
    pub surface: String,
    pub relation: IdentityRelation,
}

impl Roster {
    pub fn identity_evidence(&self) -> &[IdentityEvidence] {
        &self.evidence
    }

    /// 某章的证据（按加入顺序）。只走章索引，不扫描全书。
    pub(crate) fn chapter_evidence(
        &self,
        chapter_id: i64,
    ) -> impl DoubleEndedIterator<Item = &IdentityEvidence> {
        self.evidence_by_chapter
            .get(&chapter_id)
            .into_iter()
            .flatten()
            .map(|&i| &self.evidence[i])
    }

    fn push_evidence(&mut self, record: IdentityEvidence) {
        self.evidence_by_chapter
            .entry(record.chapter_id)
            .or_default()
            .push(self.evidence.len());
        self.evidence.push(record);
    }

    fn suggest(&mut self, from: &str, into: &str) {
        let pair = (from.to_owned(), into.to_owned());
        if from != into && !self.mutual.contains(&pair) {
            self.mutual.push(pair);
        }
    }

    /// 在模型结果成为持久别名前核对正文。保留已知身份，局部称谓仅在同一场复用。
    /// 同章再次出现的同一称谓、以及工程里已有的同名永久角色，只给出合并建议，由用户确认。
    pub fn merge_in_batch(&mut self, batch: &Batch, found: &mut Vec<RosterEntry>, lang: Lang) {
        let first = batch
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Dialogue)
            .and_then(|l| l.segment_ids.first().copied());
        let locate = |s: &str| batch.lines.iter().position(|l| l.text.contains(s));
        let mut records = Vec::new();
        found.retain(|e| !is_reserved_name(&e.name) && crate::schema::valid_name(&e.name));
        // 若整批只有一句且模型把唯一的原文标签改成了书外姓名，保留原文写法。
        let sole_tag = if found.len() == 1 && batch.dialogue_count() == 1 {
            crate::rule_hints(&batch.lines, lang)
                .into_iter()
                .flatten()
                .find_map(|h| h.candidate)
        } else {
            None
        };
        for entry in found.iter_mut() {
            entry
                .aliases
                .retain(|s| !is_reserved_name(s) && crate::schema::valid_name(s));
            // 模型擅自补全书外姓名时，优先采用可核对的文中写法。
            if self.resolve(&entry.name).is_none()
                && locate(&entry.name).is_none()
                && !is_contextual(&entry.name)
                && let Some(surface) = entry
                    .aliases
                    .iter()
                    .find(|s| locate(s).is_some() && !is_contextual(s))
                    .or(sole_tag.as_ref())
            {
                entry.name = surface.clone();
            }
            let raw = entry
                .name
                .split_once('〔')
                .filter(|(n, _)| is_contextual(n))
                .map_or_else(|| entry.name.clone(), |(n, _)| n.to_owned());
            let local = is_contextual(&raw);
            if local {
                let same_title = |r: &&IdentityEvidence| {
                    r.relation == IdentityRelation::Local
                        && r.surface == raw
                        && is_contextual(&r.canonical)
                };
                let previous = self.chapter_evidence(batch.chapter_id).rev().find(|r| {
                    same_title(r)
                        && (r.batch_no == batch.no
                            || (r.batch_no.checked_add(1) == Some(batch.no)
                                && !batch.context.is_empty()))
                });
                if let Some(r) = previous {
                    entry.name.clone_from(&r.canonical);
                } else {
                    entry.name = format!("{raw}〔{}-{}〕", batch.chapter_id, batch.no);
                    // 每个局部称谓只给一个去向，默认仍分开，由用户确认：有同名永久角色就并进它；
                    // 否则并进本章最早出现的那一个（最早那个自己也指向永久角色时，应用会顺链追到底）。
                    let existing = self
                        .entries
                        .iter()
                        .find(|e| {
                            e.existing_id.is_some()
                                && normalize_name(&e.name) == normalize_name(&raw)
                        })
                        .map(|e| e.name.clone());
                    let target = existing.or_else(|| {
                        self.chapter_evidence(batch.chapter_id)
                            .find(same_title)
                            .map(|r| r.canonical.clone())
                    });
                    if let Some(into) = target {
                        self.suggest(&entry.name, &into);
                    }
                }
            }
            // 首见保留旧接口的首个台词锚点，精确的名称位置另存。
            entry.first_seen_segment = first;
            if let Some(i) = locate(&raw) {
                records.push((
                    entry.name.clone(),
                    raw.clone(),
                    i,
                    if local {
                        IdentityRelation::Local
                    } else {
                        IdentityRelation::Name
                    },
                ));
            }
            entry.aliases.retain(|alias| {
                if normalize_name(alias) == normalize_name(&raw) {
                    return false;
                }
                // 已有两个独立原名的关系只能成为审核建议，不能把未出现的称谓写进别名。
                if !local
                    && !is_contextual(alias)
                    && self.entries.iter().any(|e| e.name == raw)
                    && self.entries.iter().any(|e| e.name == *alias)
                {
                    let pair = (alias.clone(), raw.clone());
                    if !self.mutual.contains(&pair) {
                        self.mutual.push(pair);
                    }
                    return false;
                }
                let Some(i) = locate(alias) else {
                    return false;
                };
                let relation = if crate::scene::recall_key(alias) == crate::scene::recall_key(&raw)
                {
                    IdentityRelation::Variant
                } else if is_contextual(alias) {
                    if self
                        .chapter_evidence(batch.chapter_id)
                        .any(|r| r.surface == *alias && is_contextual(&r.canonical))
                    {
                        IdentityRelation::PossibleReveal
                    } else {
                        IdentityRelation::Local
                    }
                } else {
                    IdentityRelation::Alias
                };
                records.push((entry.name.clone(), alias.clone(), i, relation));
                !local && relation == IdentityRelation::Alias && locate(&raw).is_some()
            });
        }
        self.merge_step1(found.clone());
        for (name, surface, i, relation) in records {
            let Some(e) = self.resolve(&name) else {
                continue;
            };
            let record = IdentityEvidence {
                chapter_id: batch.chapter_id,
                batch_no: batch.no,
                line_index: batch.start + i,
                segment_ids: batch.lines[i].segment_ids.clone(),
                character_id: e.existing_id,
                canonical: e.name.clone(),
                surface,
                relation,
            };
            let prior = (relation == IdentityRelation::PossibleReveal)
                .then(|| {
                    self.chapter_evidence(batch.chapter_id).rev().find(|r| {
                        r.surface == record.surface
                            && is_contextual(&r.canonical)
                            && (r.batch_no == batch.no
                                || (r.batch_no.checked_add(1) == Some(batch.no)
                                    && !batch.context.is_empty()))
                    })
                })
                .flatten()
                .map(|r| r.canonical.clone());
            if let Some(from) = prior {
                self.suggest(&from, &record.canonical);
            }
            if !self
                .chapter_evidence(batch.chapter_id)
                .rev()
                .take_while(|r| r.batch_no == batch.no)
                .any(|r| *r == record)
            {
                self.push_evidence(record);
            }
        }
    }
}
