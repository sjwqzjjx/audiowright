// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 活跃人物由当前原文和相邻上下文重新推导，场景切换及换章不沿用旧推测。

use crate::{Batch, LineKind, Roster, RosterEntry, RuleHint, normalize_name};
use std::collections::HashSet;

const ACTIVE_LIMIT: usize = 16;

// 仅在召回阶段折叠常见姓名和称谓的异体字。不能把此键用于身份合并。
pub(crate) fn recall_key(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '張' => '张',
            '趙' => '赵',
            '陳' => '陈',
            '劉' => '刘',
            '楊' => '杨',
            '馮' => '冯',
            '鄭' => '郑',
            '錢' => '钱',
            '孫' => '孙',
            '吳' => '吴',
            '葉' => '叶',
            '謝' => '谢',
            '許' => '许',
            '韓' => '韩',
            '馬' => '马',
            '顧' => '顾',
            '羅' => '罗',
            '蘇' => '苏',
            '鄧' => '邓',
            '陸' => '陆',
            '蕭' => '萧',
            '劍' => '剑',
            '龍' => '龙',
            '鳳' => '凤',
            '風' => '风',
            '雲' => '云',
            '長' => '长',
            '遠' => '远',
            '華' => '华',
            '蘭' => '兰',
            '紅' => '红',
            '寶' => '宝',
            '東' => '东',
            '門' => '门',
            '師' => '师',
            '爺' => '爷',
            '親' => '亲',
            '麗' => '丽',
            '國' => '国',
            '萬' => '万',
            '無' => '无',
            '飛' => '飞',
            '傑' => '杰',
            '曉' => '晓',
            '強' => '强',
            '陽' => '阳',
            '靜' => '静',
            '偉' => '伟',
            '濤' => '涛',
            '樂' => '乐',
            '夢' => '梦',
            '寧' => '宁',
            '達' => '达',
            '韻' => '韵',
            '貝' => '贝',
            _ => c,
        })
        .collect()
}

/// 召回用文字：正文加上行前标记里的名字。
fn recall_text(lines: &[crate::Line]) -> String {
    let mut out = String::new();
    for l in lines {
        if let Some(note) = &l.note {
            out.push_str(&note.names());
            out.push(' ');
        }
        out.push_str(&l.text);
        out.push('\n');
    }
    recall_key(&out)
}

pub(crate) fn candidates<'a>(
    roster: &'a Roster,
    batch: &Batch,
    hints: &[Option<RuleHint>],
) -> Vec<&'a RosterEntry> {
    let mentioned: HashSet<_> = hints
        .iter()
        .flatten()
        .filter_map(|h| h.candidate.as_deref())
        .filter_map(|name| roster.resolve(name))
        .map(|e| &e.name)
        .collect();
    let body = recall_text(&batch.lines);
    let before = recall_text(&batch.context);
    let recent: HashSet<_> = roster
        .previous
        .iter()
        .filter(|(id, _)| batch.context.iter().any(|l| l.segment_ids.contains(id)))
        .map(|(_, name)| name)
        .collect();
    // 只看本章证据（按章索引），不随全书证据量增长。
    let local: HashSet<_> = roster
        .chapter_evidence(batch.chapter_id)
        .filter(|r| {
            r.batch_no == batch.no
                || (r.batch_no.checked_add(1) == Some(batch.no) && !batch.context.is_empty())
        })
        .map(|r| r.canonical.as_str())
        .collect();
    let mut entries: Vec<_> = roster
        .entries()
        .iter()
        .filter(|e| crate::schema::valid_name(&e.name) && !crate::prompt::is_reserved_name(&e.name))
        .filter_map(|e| {
            let in_text = |s: &str| {
                std::iter::once(&e.name)
                    .chain(&e.aliases)
                    .any(|name| crate::roster::occurs(s, &recall_key(name)))
            };
            let (here, near) = (in_text(&body), in_text(&before));
            // 局部称谓只在同场复用；工程里已有的永久角色（如 M2 建的“师父”）原文提到时仍可选。
            let usable = !roster.is_local(&e.name)
                || recent.contains(&e.name)
                || local.contains(e.name.as_str())
                || (e.existing_id.is_some()
                    && (here || near)
                    // 同名的有好几个时，按名字选不出是哪一个
                    && roster.resolve(&e.name).is_some());
            if !usable {
                return None;
            }
            let score = if mentioned.contains(&e.name) {
                5
            } else if recent.contains(&e.name) {
                4
            } else if here {
                3
            } else if near {
                2
            } else if e.existing_id.is_some() {
                1
            } else {
                0
            };
            Some((score, roster.here.get(&e.name).copied().unwrap_or(0), e))
        })
        .collect();
    // 同样相关时先看本章出现得多的，再看角色表的顺序（全书重要度）。
    entries.sort_by_key(|&(score, here, _)| std::cmp::Reverse((score, here)));
    // 人物密集处保留全部显式命中者，平常只传小名单。
    entries
        .into_iter()
        .enumerate()
        .take_while(|(i, (score, ..))| *i < ACTIVE_LIMIT || *score >= 3)
        .take(crate::MAX_KNOWN_CHARACTERS)
        .map(|(_, (.., e))| e)
        .collect()
}

/// 名单最多带几个泛称。再多说明场面太乱，交给两步判定。
const MAX_UNNAMED: usize = 6;
/// 指的是谁全看语境，做成选项会把几个人的话归到一起。
const VAGUE: &[&str] = &["有人", "众人", "眾人", "那人", "来人", "來人"];

/// 本批原文里出现的泛称（“少年”、档案判为一类人的“执法者”），一次判定时也可以选。
/// 名字里的字、长称呼里的短称呼（“中年男人”里的“男人”）不算；档案已指明是谁的不列。
pub(crate) fn unnamed(
    roster: &Roster,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    lang: aw_text::Lang,
) -> Vec<RosterEntry> {
    let mut text = String::new();
    for l in &batch.lines {
        if l.kind == LineKind::Narration {
            text.push_str(&l.text.to_lowercase());
            text.push('\n');
        }
    }
    for h in hints.iter().flatten() {
        text.push_str(&h.candidate.as_deref().unwrap_or_default().to_lowercase());
        text.push('\n');
    }
    // “老头子”“青年会长”这样的角色名里也有泛称的字，先去掉
    for e in roster
        .entries()
        .iter()
        .filter(|e| !roster.is_local(&e.name))
    {
        let name = e.name.to_lowercase();
        if name.chars().count() > 2 && text.contains(&name) {
            text = text.replace(&name, "\n");
        }
    }
    let mut words: Vec<String> = crate::roster::unnamed_words(lang)
        .into_iter()
        .filter(|w| !VAGUE.contains(w))
        .map(str::to_owned)
        .collect();
    if lang != aw_text::Lang::En {
        // 档案里的英文词去过空格，和原文对不上，留给两步判定
        words.extend(roster.groups().cloned());
    }
    words.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    words.dedup();
    let mut found: Vec<(usize, String)> = Vec::new();
    for word in words {
        let n = count_words(&text, &word, lang);
        if n == 0 {
            continue;
        }
        text = text.replace(&word, "\n");
        let known = roster.local_owner(&word).is_some() || roster.resolve(&word).is_some();
        if !known {
            found.push((n, word));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    found.truncate(MAX_UNNAMED);
    let mut out: Vec<RosterEntry> = found
        .into_iter()
        .map(|(_, name)| {
            let (gender, age) = crate::roster::traits_of(&name);
            RosterEntry {
                name,
                aliases: Vec::new(),
                gender,
                age,
                description: String::new(),
                existing_id: None,
                first_seen_segment: None,
                person_id: None,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 英文按整词数，“the man”不算在“the manager”里。
fn count_words(text: &str, word: &str, lang: aw_text::Lang) -> usize {
    text.match_indices(word)
        .filter(|(i, w)| {
            let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            lang != aw_text::Lang::En
                || !(letter(text[..*i].chars().next_back())
                    || letter(text[i + w.len()..].chars().next()))
        })
        .count()
}

/// 给前文标上已判的说话人，并看没有档案时能不能先试一次判定：同场前文里确有两名可信说话人，
/// 且无未见标签或入场迹象时，才能省去角色发现。
pub(crate) fn prepare(roster: &Roster, batch: &mut Batch, hints: &[Option<RuleHint>]) -> bool {
    let mut seen = HashSet::new();
    for l in &mut batch.context {
        if l.kind != LineKind::Dialogue || l.note.is_some() {
            continue;
        }
        if let Some((_, speaker)) = roster
            .previous
            .iter()
            .find(|(id, _)| l.segment_ids.contains(id))
        {
            seen.insert(speaker);
            l.note = Some(crate::SpeakerNote::Estimate(speaker.clone()));
        }
    }
    let stranger = hints
        .iter()
        .flatten()
        .filter_map(|h| h.candidate.as_ref())
        .any(|n| roster.resolve(n).is_none());
    if seen.len() < 2 || stranger {
        return false;
    }
    // 上批末尾的动作也可能引出本批第一句。
    !batch
        .context
        .iter()
        .rev()
        .take_while(|l| l.kind == LineKind::Narration)
        .chain(&batch.lines)
        .filter(|l| l.kind == LineKind::Narration)
        .any(|l| crate::rules::cast_change(&l.text))
}

pub(crate) fn conflict(roster: &Roster, speaker: &str, hint: &Option<RuleHint>) -> bool {
    hint.as_ref()
        .and_then(|h| h.candidate.as_deref())
        .is_some_and(|name| {
            let candidate = roster.resolve(name).map_or(name, |e| &e.name);
            normalize_name(candidate) != normalize_name(speaker)
        })
}

mod review;
pub use review::LocalReview;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Line, make_batches, parse_roster};
    use serde_json::json;

    #[test]
    fn variants_are_for_recall_only_and_departures_disable_fast_path() {
        let entries: Vec<_> = (0..90)
            .map(|i| {
                json!({"name":format!("配角{i}"),"aliases":[],
            "gender":"unknown","age":"unknown","description":""})
            })
            .collect();
        let mut entries = entries;
        entries.push(json!({"name":"顾长风","aliases":[],"gender":"unknown","age":"unknown","description":""}));
        let mut roster =
            Roster::new(parse_roster(&json!({"characters":entries}).to_string()).unwrap());
        let lines: Vec<_> = ["“是。”", "“谁？”", "顾长风离开了。", "“顧長風？”"]
            .iter()
            .enumerate()
            .map(|(i, s)| Line {
                kind: if i == 2 {
                    LineKind::Narration
                } else {
                    LineKind::Dialogue
                },
                para: i as u32,
                segment_ids: vec![i as i64],
                note: None,
                text: s.to_string(),
            })
            .collect();
        let mut b = make_batches(1, &lines, 2, 10).pop().unwrap();
        assert_eq!(candidates(&roster, &b, &[])[0].name, "顾长风");
        assert!(roster.resolve("顧長風").is_none());
        roster.previous = vec![(0, "配角0".into()), (1, "配角1".into())];
        assert!(!prepare(&roster, &mut b, &[]));
    }
}
