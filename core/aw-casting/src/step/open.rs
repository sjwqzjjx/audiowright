// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 有全书档案时的一次判定：不思考，按台词编号直接写说话人，名单外开口的人在同一次
//! 应答里登记，所以每批都有新配角的章也只要一次请求。说话人始终由程序核对。
//! 输出不合格时整批退回两步；拿不准的句子交给 [`super::settle`] 再看一次。

use std::collections::HashSet;

use aw_cloud::LlmJsonRequest;
use aw_text::Lang;

use super::{LineCast, OUTPUT_LIMIT, StepError, StepRun, ask, merge_extracted, request, to_casts};
use crate::prompt::{lines_user, speaker_system};
use crate::{Batch, LineKind, Roster, RosterEntry, RuleHint, normalize_name, unknown_speaker};

/// 一批最多登记几个新人。更多说明场面太乱，交给两步。
const MAX_NEWCOMERS: usize = 12;
/// 没登记的称呼最多这么长，再长多半不是称呼。
const MAX_QUOTED: usize = 24;
/// 补登记的人没有经过模型确认，把握最多算这么高，会进审核。
const UNREGISTERED_CONFIDENCE: f32 = 0.7;

const INTRO_ZH: &str =
    "你是有声书的选角助手。下面文本里的台词按 D1、D2…… 编号，请判断每一句是谁说的。";
const INTRO_EN: &str = "You are the casting assistant for an audiobook. The dialogue lines below are numbered D1, D2, ... Decide who says each line.";
const RULES_ZH: &str = "7. 说话人从【说话人列表】里原样选名字；开口的人不在列表里时，写文中的人名（出现过姓名的写姓名，不写昵称），没有姓名时照抄文中对这个人最具体的称呼：编号（“8号”）、代号、牌名、外号、封号、职务都算名字；文中只有笼统说法时才写稳定且可区分的短称呼（如“老道士”）。称呼不同、分不清是否同一人时各写各的，同一称呼指不止一个人时各用不同的称呼，不得根据原著记忆补名，也不要用“他”“她”“我”；第一人称叙述者写“我（叙述者）”。不要把列表外的人的台词算到列表里的人头上。没名字不等于未知，实在看不出是谁在说时才写“未知”。\n\
8. 输出 JSON，依次为：\n\
who：每个台词编号对应说话人的名字，如 {\"D1\":\"…\",\"D2\":\"…\"}。\n\
new：登记 who 里用到、但列表里没有的人，没有则为空数组。name 与 who 里写的完全相同；aliases 列文中对这个人的其他称呼；gender 取 male / female / unknown；age 取 child / young / adult / elder / unknown；description 用一句话（20 字以内）说明身份。列表里已有的人（含别名）不要登记。\n\
doubt：说话人拿不准的台词编号。\n\
mood：只列语气明显不平静的台词，无明确证据不列，问句不一定惊讶；d 编号，e 情绪，i 强度（0–1）。";
const RULES_EN: &str = "7. Copy the speaker's name exactly from the [Speakers] list. If the speaker is not listed, write the proper name exactly as the text does, keeping its title; if there is no proper name, copy the most specific label the text uses for them (a number such as \"Number Six\", a code name, a nickname, a rank); only when the text is vague use a stable, distinctive short label, with different labels for different people. Do not guess names from memory and never use he, she or I; a first-person narrator is \"I (narrator)\". Never give an unlisted person's line to someone on the list. Having no name is not a reason for \"Unknown\": write it only if it truly cannot be determined who is speaking.\n\
8. Output JSON with, in this order:\n\
who: the speaker's name for every line number, e.g. {\"D1\":\"...\",\"D2\":\"...\"}.\n\
new: register everyone used in who but missing from the list; an empty array when there is nobody. name: identical to who; aliases: other ways the text refers to them; gender: male / female / unknown; age: child / young / adult / elder / unknown; description: one short phrase. Never register someone already listed (including by alias).\n\
doubt: numbers of the lines whose speaker you are not sure about.\n\
mood: only lines that are clearly not neutral (questions alone do not imply surprise); d: line number, e: emotion, i: intensity (0-1).";
const UNNAMED_ZH: &str = "9. “少年〔3-1〕”这样带编号的，只指本批文中那个始终认不出身份、也没有更具体称呼的人；文中另用编号、代号、外号等称呼他时（如先写“男人”，又写“8号”），写那个更具体的称呼；从上下文能看出他就是名单里的某人（例如文中先写名字、后面改称“年轻人”）时，写那个人的名字；分不清同一称呼的几个人时，不要用它，各写各的称呼。";
const UNNAMED_EN: &str = "9. Entries such as \"the man〔3-1〕\" stand for a person in this batch whose identity stays unclear and who has no more specific label; if the text also calls them by a number, code name or nickname, use that instead. If the context shows it is someone on the list (named earlier, then called \"the man\"), use that person's name. If the same words mean more than one person here, do not use the entry; give each of them their own label.";

pub(super) struct Opened {
    pub lines: Vec<Option<LineCast>>,
    /// 与规则线索矛盾的句子（`lines` 的下标）。
    pub suspect: Vec<usize>,
    /// 用到的泛称和新人，已并入 `work`。
    pub found: Vec<RosterEntry>,
    pub work: Roster,
    /// 并入之前的样子，续跑时重放。
    pub raw: Vec<RosterEntry>,
}

pub(super) async fn at_once(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    roster: &Roster,
) -> Result<Option<Opened>, StepError> {
    let unnamed = crate::scene::unnamed(roster, batch, hints, lang);
    let mut trial = roster.clone();
    let mut offered = unnamed.clone();
    merge_extracted(&mut trial, batch, &mut offered, lang);
    let speakers = super::speakers(&trial, batch, hints, &offered);
    let mut names: Vec<String> = speakers.iter().map(|e| e.name.clone()).collect();
    names.push(unknown_speaker(lang).into());

    let n = batch.dialogue_count();
    let max_new = n.min(MAX_NEWCOMERS);
    let user = lines_user(lang, batch, hints, &speakers, &[]);
    let (intro, rules, about_unnamed) = match lang {
        Lang::En => (INTRO_EN, RULES_EN, UNNAMED_EN),
        _ => (INTRO_ZH, RULES_ZH, UNNAMED_ZH),
    };
    let mut system = speaker_system(lang, intro, rules);
    if !offered.is_empty() {
        system.push('\n');
        system.push_str(about_unnamed);
    }
    let max_tokens = (1000 + 40 * u32::try_from(n).unwrap_or(u32::MAX / 120)).min(OUTPUT_LIMIT);
    let schema = crate::schema::open_lines_schema(n, max_new);
    let mut req = request(system, user, "casting_lines", schema, max_tokens);
    req.quick = true;
    // 不思考时随机性只会带来错判
    req.temperature = 0.0;
    // 漏了登记但照抄了文中的称呼，由程序补登记
    let quoted = |s: &str| {
        (2..=MAX_QUOTED).contains(&s.chars().count())
            && !crate::prompt::is_reserved_name(s)
            && !is_pronoun(s)
            && batch
                .lines
                .iter()
                .any(|l| l.kind == LineKind::Narration && crate::roster::occurs(&l.text, s))
    };
    let accepts = |s: &str| names.iter().any(|n| n == s) || trial.resolve(s).is_some() || quoted(s);
    let answer = ask(run, lang, req, 1, |raw| {
        crate::schema::parse_open_lines(raw, n, max_new, accepts)
    })
    .await;
    let (new, mut verdicts) = match answer {
        Ok(v) => v,
        Err(StepError::Invalid(_)) => return Ok(None),
        Err(e) => return Err(e),
    };

    // 每个选项背后是谁：名单里的人用原名，泛称和新人用并入前的称呼
    let mut raw: Vec<RosterEntry> = Vec::new();
    let mut add = |e: &RosterEntry| {
        let key = normalize_name(&e.name);
        if !raw.iter().any(|r| normalize_name(&r.name) == key) {
            raw.push(e.clone());
        }
        key
    };
    let mut titles = (HashSet::new(), HashSet::new());
    let mut picks: Vec<Result<String, String>> = Vec::new();
    for v in &mut verdicts {
        let newcomer = new.iter().find(|e| e.name == v.speaker);
        // 名单里的人，或者写成了他的别名
        let listed = if names.contains(&v.speaker) {
            Some(v.speaker.clone())
        } else if newcomer.is_none() {
            trial.resolve(&v.speaker).map(|e| e.name.clone())
        } else {
            None
        };
        let local = listed
            .as_ref()
            .and_then(|name| offered.iter().position(|e| e.name == *name));
        picks.push(match (local, listed, newcomer) {
            (Some(i), ..) => {
                let key = add(&unnamed[i]);
                titles.0.insert(key.clone());
                Ok(key)
            }
            (_, Some(name), _) => Err(name),
            (.., Some(e)) => {
                let key = add(e);
                titles.1.insert(key.clone());
                Ok(key)
            }
            _ => {
                v.confidence = v.confidence.min(UNREGISTERED_CONFIDENCE);
                Ok(add(&unregistered(&v.speaker)))
            }
        });
    }
    // “少年〔3-1〕”之外又登记了一个“少年”：是两个人，名字却分不开
    if !titles.0.is_disjoint(&titles.1) {
        return Ok(None);
    }
    raw.sort_by(|a, b| a.name.cmp(&b.name));
    let mut work = roster.clone();
    let mut found = raw.clone();
    merge_extracted(&mut work, batch, &mut found, lang);
    if found.len() != raw.len() {
        return Ok(None);
    }
    let who = |pick: &Result<String, String>| match pick {
        Ok(key) => raw
            .iter()
            .position(|r| normalize_name(&r.name) == *key)
            .map(|i| found[i].name.clone()),
        Err(name) => Some(name.clone()),
    };
    let mut speakers = picks.iter().map(who);
    let lines = to_casts(batch, &work, verdicts, |_| speakers.next().flatten());
    let suspect = lines
        .iter()
        .zip(hints)
        .enumerate()
        .filter(|(_, (v, h))| {
            let speaker = v.as_ref().and_then(|v| v.speaker.as_deref());
            speaker.is_some_and(|s| !agrees(&work, s, h))
        })
        .map(|(i, _)| i)
        .collect();
    Ok(Some(Opened {
        lines,
        suspect,
        found,
        work,
        raw,
    }))
}

/// 代词不能当称呼。
pub(super) fn is_pronoun(s: &str) -> bool {
    const EN: &[&str] = &[
        "he", "she", "it", "they", "we", "you", "him", "her", "them", "his", "their", "who", "the",
        "one", "someone",
    ];
    s == "有人"
        || s.starts_with(['他', '她', '它', '我', '你', '您', '咱', '谁', '这', '那'])
        || EN.contains(&s.to_lowercase().as_str())
}

fn unregistered(name: &str) -> RosterEntry {
    let (gender, age) = crate::roster::traits_of(name);
    RosterEntry {
        name: name.to_owned(),
        aliases: Vec::new(),
        gender,
        age,
        description: String::new(),
        existing_id: None,
        first_seen_segment: None,
        person_id: None,
    }
}

/// 与规则线索不矛盾。线索不是认识的人、却含着认识的名字时，是规则切错了词
/// （“不等陈伶”“陈伶回过神”），不算数。
pub(super) fn agrees(roster: &Roster, speaker: &str, hint: &Option<RuleHint>) -> bool {
    let Some(said) = hint.as_ref().and_then(|h| h.candidate.as_deref()) else {
        return true;
    };
    // “少年”就是当场编了号的“少年〔3-1〕”
    if normalize_name(said) == normalize_name(crate::display_name(speaker))
        || !crate::scene::conflict(roster, speaker, hint)
    {
        return true;
    }
    roster.resolve(said).is_none()
        && roster.entries().iter().any(|e| {
            let mut names = std::iter::once(&e.name).chain(&e.aliases);
            names.any(|n| {
                let n = crate::display_name(n);
                n.chars().count() >= 2 && said != n && said.contains(n)
            })
        })
}
