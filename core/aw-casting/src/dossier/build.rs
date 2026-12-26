// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 建档案：扫描全书 → 请 AI 认人 → 归并不同叫法 → 找“先有称呼、后有名字” → 本机校验后存下。
//! AI 说了不算：名字和别名要在给出的原文里，泛称不当别名，自动合并要有两个名字同现的原文，
//! 且不与用户的决定冲突，其余只作建议。

use std::collections::{HashMap, HashSet};

use aw_cloud::LlmJsonRequest;
use aw_project::{
    DossierUpdate, Person, PersonHint, PersonKind, PersonLocal, PersonSource, Project,
};
use aw_text::Lang;
use futures::{StreamExt, TryStreamExt, stream};

use super::ask::{
    self, Known, Link, PAIRS_PER_CALL, PEOPLE_PER_CALL, REVEALS_PER_CALL, Reveal, ask_each,
};
use super::cast::{by_id, root};
use super::scan::{
    Candidate, Collector, MAX_CANDIDATES, Paragraph, Place, Scanner, excerpt, paragraphs,
};
use super::sync::sync;
use crate::job::cache::BatchCache;
use crate::normalize_name;
use crate::roster::{is_contextual, unnamed_words};
use crate::step::StepError;

/// 同时几个请求。
const PARALLEL: usize = 2;
const MAX_PAIRS: usize = 200;
const MAX_REVEALS: usize = 40;
/// 出名前几章里找称呼。
const LOOK_BACK: usize = 3;
/// 归并、揭晓的片段比认人的长一些。
const WIDE_SIDE: usize = 70;
/// 提到太少的人不去找之前的称呼。
const REVEAL_MENTIONS: u32 = 5;

pub(crate) struct Build<'a, S> {
    pub project: &'a Project,
    pub lang: Lang,
    /// 要看的章，按书中顺序。
    pub chapters: &'a [i64],
    pub fingerprint: String,
    pub cache: BatchCache<'a>,
    pub send: S,
    /// 进度：（已完成请求，总请求，已认出的人数）。
    pub progress: &'a dyn Fn(u32, u32, u32),
}

struct Scan {
    found: Vec<Candidate>,
    near: HashMap<(usize, usize), Vec<Place>>,
}

/// 一个候选写法对应的条目。
struct Item {
    person: Person,
    /// 这次请 AI 看的。
    fresh: bool,
    /// AI 说的主名、别名恰好是另一个候选：（写法，是不是主名）。要逐对核实，不直接当别名。
    points: Vec<(String, bool)>,
}

impl<S: AsyncFn(LlmJsonRequest) -> Result<String, StepError>> Build<'_, S> {
    fn text(&self, chapter: usize) -> Result<Vec<Paragraph>, StepError> {
        let body = self.project.chapter_body(self.chapters[chapter])?;
        Ok(paragraphs(&body, self.lang))
    }

    async fn scan(&self, known: &[String]) -> Result<Scan, StepError> {
        let mut scanner = Scanner::new(self.lang);
        for i in 0..self.chapters.len() {
            scanner.add(&self.text(i)?);
            // 让出线程，暂停和取消能及时生效
            tokio::task::yield_now().await;
        }
        let names = scanner.finish(known, MAX_CANDIDATES);
        let mut collector = Collector::new(names, self.lang, self.chapters.len());
        for i in 0..self.chapters.len() {
            collector.add(i, &self.text(i)?);
            tokio::task::yield_now().await;
        }
        Ok(Scan {
            found: collector.found,
            near: collector.near,
        })
    }

    pub async fn run(self) -> Result<(), StepError> {
        sync(self.project, PersonSource::Project)?;
        (self.progress)(0, 0, 0);
        let rows = self.project.people()?;
        let known: Vec<String> = rows
            .iter()
            .filter(|p| p.kind != PersonKind::Other)
            .flat_map(|p| std::iter::once(&p.name).chain(&p.aliases).cloned())
            .collect();
        let scan = self.scan(&known).await?;
        let mut items = self.recognise(&scan, &rows).await?;
        let mut update = DossierUpdate {
            fingerprint: self.fingerprint.clone(),
            ..Default::default()
        };
        let asked = items.iter().flatten().filter(|i| i.fresh).count();
        let calls = asked.div_ceil(PEOPLE_PER_CALL);
        let done = self
            .merge(&scan, &mut items, &rows, &mut update, calls)
            .await?;
        self.reveal(&scan, &items, &mut update, done).await?;
        update.people = items.into_iter().flatten().map(|i| i.person).collect();
        self.project.save_dossier(&update)?;
        sync(self.project, PersonSource::Project)?;
        Ok(())
    }

    /// 每个候选找到已有条目，没有的请 AI 判断。只是别人别名的不单独成条。
    async fn recognise(
        &self,
        scan: &Scan,
        rows: &[Person],
    ) -> Result<Vec<Option<Item>>, StepError> {
        let by_name: HashMap<String, &Person> =
            rows.iter().map(|p| (normalize_name(&p.name), p)).collect();
        let aliases: HashSet<String> = rows
            .iter()
            .flat_map(|p| p.aliases.iter().map(|a| normalize_name(a)))
            .collect();
        let mut items: Vec<Option<Item>> = Vec::new();
        let mut questions = Vec::new();
        for (i, c) in scan.found.iter().enumerate() {
            let key = normalize_name(&c.surface);
            let row = by_name.get(&key).copied();
            // 工程里原有的、章内发现的角色也请 AI 看一次：可能是一类人，或另有叫法
            let unseen = row.is_none_or(|p| p.mentions == 0);
            let fresh = unseen && !c.excerpts.is_empty();
            if row.is_none() && (aliases.contains(&key) || !fresh) {
                items.push(None);
                continue;
            }
            let base = row
                .cloned()
                .unwrap_or_else(|| blank(-(i as i64) - 1, &c.surface));
            if fresh {
                questions.push(i);
            }
            items.push(Some(Item {
                person: Person {
                    mentions: c.mentions,
                    chapter_count: c.chapters,
                    first_chapter: c.first.map(|p| self.chapters[p.0]),
                    evidence_segment: c.first_segment,
                    ..base
                },
                fresh,
                points: Vec::new(),
            }));
        }
        let candidates: HashSet<String> = scan
            .found
            .iter()
            .map(|c| normalize_name(&c.surface))
            .collect();
        let calls: Vec<&[usize]> = questions.chunks(PEOPLE_PER_CALL).collect();
        // 归并和揭晓的请求数这时还不知道，各先按一次算
        let total = calls.len() as u32 + 2;
        let (mut done, mut people) = (0, 0);
        let mut answers = stream::iter(calls.iter().map(|part| async move {
            let forms: Vec<(&str, &[String])> = part
                .iter()
                .map(|&i| {
                    let c = &scan.found[i];
                    (c.surface.as_str(), c.excerpts.as_slice())
                })
                .collect();
            ask_each(
                &self.send,
                &self.cache,
                &forms,
                |f| ask::people(self.lang, f),
                ask::parse_people,
            )
            .await
            .map(|a| (*part, a))
        }))
        .buffered(PARALLEL);
        while let Some((part, answer)) = answers.try_next().await? {
            for (&i, known) in part.iter().zip(answer) {
                match (known, &mut items[i]) {
                    (Some(known), Some(item)) => {
                        people += u32::from(known.kind == PersonKind::Person);
                        accept(item, known, &scan.found[i], &candidates);
                    }
                    // 没答出来的：已有条目留着，下次整理再问；新写法不进档案，选到那一章时再认
                    (None, Some(item)) if item.person.id > 0 => item.person.mentions = 0,
                    (None, slot) => *slot = None,
                    (Some(_), None) => {}
                }
            }
            done += 1;
            (self.progress)(done, total, people);
        }
        drop(answers);
        drop_shared(&mut items, scan);
        Ok(items)
    }

    /// 本机找出可能是同一人的写法，请 AI 逐对判断，再按规则合并或给建议。
    async fn merge(
        &self,
        scan: &Scan,
        items: &mut [Option<Item>],
        rows: &[Person],
        update: &mut DossierUpdate,
        before: usize,
    ) -> Result<u32, StepError> {
        let settled = self.settled_pairs(rows)?;
        let pairs = pairs(scan, items, self.lang, &settled);
        let mut questions = Vec::with_capacity(pairs.len());
        for &(a, b) in &pairs {
            let mut texts = Vec::new();
            for &(ch, para, at) in scan.near.get(&key(a, b)).into_iter().flatten() {
                if let Some(p) = self.text(ch)?.get(para) {
                    texts.push(excerpt(&p.text, at, at, WIDE_SIDE));
                }
            }
            if texts.is_empty() {
                let first = |i: usize| scan.found[i].excerpts.first().cloned();
                texts.extend(first(a).into_iter().chain(first(b)));
            }
            questions.push((
                scan.found[a].surface.as_str(),
                scan.found[b].surface.as_str(),
                texts,
            ));
        }
        let mut verdicts = Vec::new();
        let total = (before + questions.len().div_ceil(PAIRS_PER_CALL) + 1) as u32;
        let mut done = before as u32;
        let people = count_people(items);
        let mut answers = stream::iter(questions.chunks(PAIRS_PER_CALL).map(|part| async move {
            ask_each(
                &self.send,
                &self.cache,
                part,
                |p| ask::links(self.lang, p),
                ask::parse_links,
            )
            .await
        }))
        .buffered(PARALLEL);
        while let Some(part) = answers.try_next().await? {
            // 答不出来的不合并
            verdicts.extend(part.into_iter().map(|v| v.unwrap_or(Link::Different)));
            done += 1;
            (self.progress)(done, total, people);
        }
        let refused: Vec<(i64, i64)> = self
            .project
            .person_hints()?
            .iter()
            .filter(|h| h.dismissed)
            .flat_map(|h| [(h.from, h.into), (h.into, h.from)])
            .collect();
        decide(scan, items, &pairs, &verdicts, &refused, update);
        Ok(done)
    }

    /// 用户说过不是同一人的，和已经并在一起的，不再问。
    fn settled_pairs(&self, rows: &[Person]) -> Result<HashSet<(i64, i64)>, StepError> {
        let ids = by_id(rows);
        let mut out: HashSet<(i64, i64)> = self
            .project
            .person_hints()?
            .iter()
            .flat_map(|h| [(h.from, h.into), (h.into, h.from)])
            .collect();
        for p in rows {
            if let Some(r) = root(&ids, p.id).filter(|r| r.id != p.id) {
                out.extend([(p.id, r.id), (r.id, p.id)]);
            }
        }
        Ok(out)
    }

    /// 新认出的人，首次报名处附近有“少年”这类称呼时，问前面几章的称呼是不是他。
    async fn reveal(
        &self,
        scan: &Scan,
        items: &[Option<Item>],
        update: &mut DossierUpdate,
        before: u32,
    ) -> Result<(), StepError> {
        let words = unnamed_words(self.lang);
        let mut asked = Vec::new();
        for (c, item) in scan.found.iter().zip(items) {
            let Some(item) = item.as_ref().filter(|i| {
                i.fresh && i.person.kind == PersonKind::Person && i.person.merged_into.is_none()
            }) else {
                continue;
            };
            let Some((ch, para, at)) = c.first.filter(|_| c.mentions >= REVEAL_MENTIONS) else {
                continue;
            };
            if asked.len() >= MAX_REVEALS {
                break;
            }
            if let Some(r) = self.reveal_question(item, &words, ch, para, at)? {
                asked.push(r);
            }
            tokio::task::yield_now().await;
        }
        let steps = asked.len().div_ceil(REVEALS_PER_CALL) as u32;
        let people = count_people(items);
        (self.progress)(before, before + steps, people);
        let mut calls = stream::iter(asked.chunks(REVEALS_PER_CALL).map(|part| async move {
            ask_each(
                &self.send,
                &self.cache,
                part,
                |p| ask::reveals(self.lang, p),
                ask::parse_reveals,
            )
            .await
        }))
        .buffered(PARALLEL);
        let mut answers: Vec<Option<Vec<usize>>> = Vec::with_capacity(asked.len());
        let mut done = before;
        while let Some(part) = calls.try_next().await? {
            answers.extend(part);
            done += 1;
            (self.progress)(done, before + steps, people);
        }
        drop(calls);
        let mut claims: HashMap<(i64, &str), Vec<i64>> = HashMap::new();
        for (r, picked) in asked.iter().zip(&answers) {
            for n in picked.iter().flatten() {
                if let Some((chapter, _)) = n.checked_sub(1).and_then(|k| r.sections.get(k)) {
                    let who = claims.entry((*chapter, r.word.as_str())).or_default();
                    if !who.contains(&r.person) {
                        who.push(r.person);
                    }
                }
            }
        }
        // 同一章的同一个称呼被两个人认领时谁都不算
        update.locals = claims
            .into_iter()
            .filter(|(_, who)| who.len() == 1)
            .map(|((chapter_id, word), who)| PersonLocal {
                person_id: who[0],
                chapter_id,
                surface: word.to_owned(),
            })
            .collect();
        update
            .locals
            .sort_by(|a, b| (a.chapter_id, &a.surface).cmp(&(b.chapter_id, &b.surface)));
        Ok(())
    }

    fn reveal_question(
        &self,
        item: &Item,
        words: &[&str],
        ch: usize,
        para: usize,
        at: usize,
    ) -> Result<Option<Reveal>, StepError> {
        let here = self.text(ch)?;
        // 首次报名之前的几段（含本段前半）里的称呼
        let mut lead: String = here[para.saturating_sub(6)..para]
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        lead.push(' ');
        lead.push_str(&here[para].text);
        let lead = lead.to_lowercase();
        let Some(word) = words
            .iter()
            // 同一处“中年男人”和“男人”都对得上时取长的
            .filter_map(|w| lead.rfind(w).map(|i| (i + w.len(), w.len(), *w)))
            .max()
            .map(|(.., w)| w)
        else {
            return Ok(None);
        };
        let mut sections = Vec::new();
        for i in ch.saturating_sub(LOOK_BACK)..=ch {
            let text = if i == ch { None } else { Some(self.text(i)?) };
            let body = text.as_ref().unwrap_or(&here);
            let hits: Vec<String> = body
                .iter()
                .filter_map(|p| {
                    let lower = p.text.to_lowercase();
                    let start = lower.find(word)?;
                    // 个别字母转小写后字节数会变，位置对不上的不用
                    p.text.get(start..start + word.len())?;
                    Some(excerpt(&p.text, start, start + word.len(), WIDE_SIDE / 2))
                })
                .take(3)
                .collect();
            if !hits.is_empty() {
                sections.push((self.chapters[i], hits.join(" / ")));
            }
        }
        Ok((!sections.is_empty()).then(|| Reveal {
            person: item.person.id,
            name: item.person.name.clone(),
            first: excerpt(&here[para].text, at, at, WIDE_SIDE * 2),
            word: word.to_owned(),
            sections,
        }))
    }
}

fn count_people(items: &[Option<Item>]) -> u32 {
    let people = items.iter().flatten();
    people
        .filter(|i| i.person.kind == PersonKind::Person)
        .count() as u32
}

fn blank(id: i64, name: &str) -> Person {
    Person {
        id,
        name: name.to_owned(),
        aliases: Vec::new(),
        gender: aw_project::Gender::Unknown,
        age: aw_project::AgeGroup::Unknown,
        description: String::new(),
        kind: PersonKind::Other,
        source: PersonSource::Ai,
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

/// 核对 AI 的判断。名字和别名要和这个写法出现在同一段原文里，泛称一律不要。
fn accept(item: &mut Item, known: Known, c: &Candidate, candidates: &HashSet<String>) {
    let p = &mut item.person;
    if p.locked || p.excluded {
        return;
    }
    let usable = |n: &str| {
        !is_contextual(n)
            && !crate::prompt::is_reserved_name(n)
            && normalize_name(n) != normalize_name(&c.surface)
            && c.excerpts
                .iter()
                .any(|e| e.contains(n) && e.contains(&c.surface))
    };
    p.kind = if is_contextual(&c.surface) && known.kind == PersonKind::Person {
        PersonKind::Group
    } else {
        known.kind
    };
    for (i, a) in std::iter::once(&known.name)
        .chain(&known.aliases)
        .enumerate()
    {
        let main = i == 0;
        if candidates.contains(&normalize_name(a)) {
            item.points.push((normalize_name(a), main));
        } else if usable(a) && *a != p.name && !p.aliases.contains(a) {
            if main && p.character_id.is_none() {
                // 有更完整的名字时它当主名；工程里已有的角色不改名
                let old = std::mem::replace(&mut p.name, a.clone());
                p.aliases.push(old);
            } else {
                p.aliases.push(a.clone());
            }
        }
    }
    if p.gender == aw_project::Gender::Unknown {
        p.gender = known.gender;
    }
    if p.age == aw_project::AgeGroup::Unknown {
        p.age = known.age;
    }
    if p.description.is_empty() {
        p.description = known.description;
    }
}

/// 新认出的几个人都有的别名对谁都不生效；别人已占用的主名退回原写法。
fn drop_shared(items: &mut [Option<Item>], scan: &Scan) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for p in items.iter().flatten().map(|i| &i.person) {
        for n in std::iter::once(&p.name).chain(&p.aliases) {
            *count.entry(normalize_name(n)).or_default() += 1;
        }
    }
    let shared = |n: &str| count.get(&normalize_name(n)).is_some_and(|n| *n > 1);
    for (item, c) in items.iter_mut().zip(&scan.found) {
        let Some(item) = item.as_mut().filter(|i| i.fresh && !i.person.locked) else {
            continue;
        };
        let p = &mut item.person;
        if shared(&p.name) && p.character_id.is_none() {
            p.name.clone_from(&c.surface);
            p.aliases.retain(|a| *a != c.surface);
        }
        p.aliases.retain(|a| !shared(a));
    }
}

fn key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// 值得问的对子（并进去的在前）：AI 提到对方的写法、互相包含、昵称带对方名字里的字。
fn pairs(
    scan: &Scan,
    items: &[Option<Item>],
    lang: Lang,
    settled: &HashSet<(i64, i64)>,
) -> Vec<(usize, usize)> {
    let index: HashMap<String, usize> = scan
        .found
        .iter()
        .enumerate()
        .map(|(i, c)| (normalize_name(&c.surface), i))
        .collect();
    let person = |i: usize| {
        let item = items[i].as_ref()?;
        (item.person.kind == PersonKind::Person && !item.person.excluded).then_some(item)
    };
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |from: usize, into: usize| {
        let (Some(a), Some(b)) = (person(from), person(into)) else {
            return;
        };
        let both_roles = a.person.character_id.is_some() && b.person.character_id.is_some();
        if from == into
            || !(a.fresh || b.fresh)
            || settled.contains(&(a.person.id, b.person.id))
            || out.len() >= MAX_PAIRS
            || !seen.insert(key(from, into))
        {
            return;
        }
        // 工程角色的名字优先保留
        let swap = !both_roles && a.person.character_id.is_some();
        out.push(if swap { (into, from) } else { (from, into) });
    };
    for (i, item) in items.iter().enumerate() {
        let Some(item) = item.as_ref().filter(|i| i.fresh) else {
            continue;
        };
        for (name, main) in &item.points {
            match index.get(name) {
                Some(&j) if *main => push(i, j),
                Some(&j) => push(j, i),
                None => {}
            }
        }
    }
    for i in 0..items.len() {
        for j in i + 1..items.len() {
            if person(i).is_none() || person(j).is_none() {
                continue;
            }
            let (a, b) = (&scan.found[i].surface, &scan.found[j].surface);
            if let Some(longer_first) = contains(a, b, lang) {
                // 长的写法一般是全名；中文“小玉姐”比“小玉”少见时以常见的为准
                let (long, short) = if longer_first { (i, j) } else { (j, i) };
                let common =
                    lang != Lang::En && scan.found[short].mentions > scan.found[long].mentions;
                if common {
                    push(long, short);
                } else {
                    push(short, long);
                }
            } else if lang != Lang::En && scan.near.contains_key(&(i, j)) {
                if nickname(a, b) {
                    push(i, j);
                } else if nickname(b, a) {
                    push(j, i);
                }
            }
        }
    }
    out
}

/// 一个写法是否包含另一个；`true` 表示前者更长。英文按单词比，头衔不算。
fn contains(a: &str, b: &str, lang: Lang) -> Option<bool> {
    if lang == Lang::En {
        const TITLES: &[&str] = &[
            "mr",
            "mrs",
            "ms",
            "miss",
            "dr",
            "sir",
            "lady",
            "lord",
            "madam",
            "madame",
            "monsieur",
            "captain",
            "aunt",
            "uncle",
            "professor",
            "father",
            "mother",
            "colonel",
            "major",
            "inspector",
        ];
        let words = |s: &str| -> Vec<String> {
            s.split_whitespace()
                .map(|w| w.trim_matches('.').to_lowercase())
                .filter(|w| !TITLES.contains(&w.as_str()))
                .collect()
        };
        let (x, y) = (words(a), words(b));
        if x.is_empty() || y.is_empty() {
            return None;
        }
        let within = |s: &[String], l: &[String]| s.iter().all(|w| l.contains(w));
        return if within(&y, &x) {
            Some(x.len() >= y.len())
        } else {
            within(&x, &y).then_some(false)
        };
    }
    let long = |s: &str| s.chars().count() >= 2;
    if long(b) && a.contains(b) {
        Some(true)
    } else {
        (long(a) && b.contains(a)).then_some(false)
    }
}

/// “阿伶、蒙哥”这类昵称，中间的字在 `full` 里。
fn nickname(nick: &str, full: &str) -> bool {
    let c: Vec<char> = nick.chars().collect();
    let [a, b] = c[..] else { return false };
    let core = if "阿小老大".contains(a) {
        b
    } else if "哥姐爷爺叔姨婶嬸嫂兄弟妹总總少".contains(b) {
        a
    } else {
        return false;
    };
    full.chars().count() >= 2 && full.contains(core)
}

/// 有同现原文、去向唯一、用户没动过的才自动合并，其余给建议。
fn decide(
    scan: &Scan,
    items: &mut [Option<Item>],
    pairs: &[(usize, usize)],
    verdicts: &[Link],
    refused: &[(i64, i64)],
    update: &mut DossierUpdate,
) {
    let same: HashSet<(usize, usize)> = pairs
        .iter()
        .zip(verdicts)
        .filter(|(_, v)| **v == Link::Same)
        .map(|(p, _)| key(p.0, p.1))
        .collect();
    // 用户说过“不是同一人”的两个（含此前并进来的），不能经别人间接并到一起
    let place = |id: i64| {
        items
            .iter()
            .position(|x| x.as_ref().is_some_and(|x| x.person.id == id))
    };
    let refused: Vec<(usize, usize)> = refused
        .iter()
        .filter_map(|&(a, b)| Some((place(a)?, place(b)?)))
        .collect();
    let mut target: HashMap<usize, usize> = HashMap::new();
    for (&(from, into), verdict) in pairs.iter().zip(verdicts) {
        if *verdict == Link::Different {
            continue;
        }
        let rivals: Vec<usize> = pairs
            .iter()
            .filter(|p| p.0 == from && p.1 != into && same.contains(&key(p.0, p.1)))
            .map(|p| p.1)
            .collect();
        // 另有去向时，那些人得都和这一个是同一人
        let unique = rivals.iter().all(|&r| same.contains(&key(r, into)));
        let free = |i: usize| {
            items[i]
                .as_ref()
                .is_some_and(|x| !x.person.locked && !x.person.excluded)
        };
        let role = |i: usize| {
            items[i]
                .as_ref()
                .is_some_and(|x| x.person.character_id.is_some())
        };
        let auto = *verdict == Link::Same
            && unique
            && free(from)
            && !(role(from) && role(into))
            && scan.near.contains_key(&key(from, into));
        let last = |mut i: usize| {
            for _ in 0..items.len() {
                match target.get(&i) {
                    Some(&n) => i = n,
                    None => break,
                }
            }
            i
        };
        let clash = refused
            .iter()
            .any(|&(a, b)| last(a) == last(from) && last(b) == last(into));
        if auto && !clash && !target.contains_key(&from) && last(into) != from {
            target.insert(from, into);
            continue;
        }
        if last(from) == last(into) {
            continue;
        }
        let id = |i: usize| items[i].as_ref().map(|x| x.person.id);
        if let (Some(from), Some(into)) = (id(from), id(into)) {
            update.hints.push(PersonHint {
                from,
                into,
                reason: if *verdict == Link::Disguise {
                    "可能是化名或双重身份"
                } else {
                    "叫法相近"
                }
                .into(),
                dismissed: false,
            });
        }
    }
    for (from, into) in target {
        let id = items[into].as_ref().map(|x| x.person.id);
        if let Some(item) = &mut items[from] {
            item.person.merged_into = id;
        }
    }
}
