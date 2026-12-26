// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 两步约束的 schema（固定字段顺序的原样字符串，见 M0 ④）与本地校验。
//! 校验错误是给模型看的中文说明，重试时附在提示词后面。

use crate::RosterEntry;
use aw_project::{AgeGroup, Emotion, Gender};
use serde::Deserialize;

pub(crate) const MAX_NAMES: usize = 128;
pub(crate) const MAX_ALIASES: usize = 24;
pub(crate) const MAX_NAME: usize = 96;
pub(crate) const MAX_DESCRIPTION: usize = 320;

pub(crate) fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn valid_field(value: &str, limit: usize) -> bool {
    value.chars().take(limit + 1).count() <= limit && !value.chars().any(unsafe_char)
}

pub(crate) fn valid_name(name: &str) -> bool {
    valid_field(name, MAX_NAME) && !crate::normalize_name(name).is_empty()
}

/// 角色表里的一项。
fn character_schema() -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["name","aliases","gender","age","description"],"#,
            r#""properties":{{"name":{{"type":"string","minLength":1,"maxLength":{name}}},"aliases":{{"type":"array","maxItems":{aliases},"items":{{"type":"string","minLength":1,"maxLength":{name}}}}},"#,
            r#""gender":{{"enum":{genders}}},"age":{{"enum":{ages}}},"description":{{"type":"string","maxLength":{description}}}}}}}"#
        ),
        name = MAX_NAME,
        aliases = MAX_ALIASES,
        description = MAX_DESCRIPTION,
        genders = enum_list(Gender::ALL.iter().map(|g| g.as_str())),
        ages = enum_list(AgeGroup::ALL.iter().map(|a| a.as_str())),
    )
}

/// 一次判定：每句的说话人以台词编号为键（按位置对应的数组会整批错位），再登记名单外
/// 开口的人（至多 `max_new` 个），最后只列拿不准的和语气明显的句子。
/// 新人的名字事先不知道，说话人只能限定为字符串，由 [`parse_open_lines`] 核对。
pub(crate) fn open_lines_schema(n: usize, max_new: usize) -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["who","new","doubt","mood"],"#,
            r#""properties":{{"who":{who},"#,
            r#""new":{{"type":"array","maxItems":{max_new},"items":{item}}},"#,
            r#""doubt":{{"type":"array","maxItems":{n},"items":{{"type":"integer","minimum":1,"maximum":{n}}}}},"#,
            r#""mood":{{"type":"array","maxItems":{n},"items":{{"type":"object","additionalProperties":false,"#,
            r#""required":["d","e","i"],"properties":{{"d":{{"type":"integer","minimum":1,"maximum":{n}}},"#,
            r#""e":{{"enum":{emotions}}},"i":{{"type":"number","minimum":0,"maximum":1}}}}}}}}}}}}"#
        ),
        who = who_schema(1..=n),
        max_new = max_new,
        item = character_schema(),
        n = n,
        emotions = enum_list(
            Emotion::ALL
                .iter()
                .filter(|e| **e != Emotion::Neutral)
                .map(|e| e.as_str())
        ),
    )
}

/// 复核：只为 `open` 里的台词编号写说话人。
pub(crate) fn settle_schema(open: &[usize]) -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["who","doubt"],"#,
            r#""properties":{{"who":{who},"doubt":{{"type":"array","maxItems":{n},"items":{{"enum":{open:?}}}}}}}}}"#
        ),
        who = who_schema(open.iter().copied()),
        n = open.len(),
        open = open,
    )
}

/// `{"D1":"名字",…}`。
fn who_schema(lines: impl Iterator<Item = usize>) -> String {
    let keys: Vec<String> = lines.map(line_key).collect();
    let fields: Vec<String> = keys
        .iter()
        .map(|k| format!(r#""{k}":{{"type":"string","minLength":1,"maxLength":{MAX_NAME}}}"#))
        .collect();
    format!(
        r#"{{"type":"object","additionalProperties":false,"required":{},"properties":{{{}}}}}"#,
        enum_list(keys.iter().map(String::as_str)),
        fields.join(",")
    )
}

fn line_key(n: usize) -> String {
    format!("D{n}")
}

/// 第 1 步：本批开口说话的角色，最多 `max_characters` 个（本批台词句数：说话的角色不会更多）。
/// 数组设上限，小模型反复列同一批角色时也会停下，不会一直写到 maxTokens。
pub fn roster_schema(max_characters: usize) -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["characters"],"#,
            r#""properties":{{"characters":{{"type":"array","maxItems":{max},"items":{item}}}}}}}"#
        ),
        max = max_characters.min(MAX_NAMES),
        item = character_schema(),
    )
}

/// 第 2 步：`n` 句台词按位置对应，speaker 限定在 `speakers` 里。
pub fn lines_schema(n: usize, speakers: &[String]) -> String {
    lines_schema_with_keys(n, speakers, false)
}

fn keys(short: bool) -> [&'static str; 4] {
    if short {
        ["s", "e", "i", "c"]
    } else {
        ["speaker", "emotion", "intensity", "confidence"]
    }
}

pub(crate) fn lines_schema_with_keys(n: usize, speakers: &[String], short: bool) -> String {
    let [s, e, i, c] = keys(short);
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["lines"],"#,
            r#""properties":{{"lines":{{"type":"array","minItems":{n},"maxItems":{n},"items":{{"#,
            r#""type":"object","additionalProperties":false,"#,
            r#""required":["{s}","{e}","{i}","{c}"],"properties":{{"#,
            r#""{s}":{{"enum":{speakers}}},"{e}":{{"enum":{emotions}}},"#,
            r#""{i}":{{"type":"number","minimum":0,"maximum":1}},"#,
            r#""{c}":{{"type":"number","minimum":0,"maximum":1}}}}}}}}}}}}"#
        ),
        n = n,
        s = s,
        e = e,
        i = i,
        c = c,
        speakers = enum_list(speakers.iter().map(String::as_str)),
        emotions = enum_list(Emotion::ALL.iter().map(|e| e.as_str())),
    )
}

fn enum_list<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let quoted: Vec<String> = items
        .map(|s| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()))
        .collect();
    format!("[{}]", quoted.join(","))
}

/// 第 2 步的一项。
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub speaker: String,
    pub emotion: Emotion,
    pub intensity: f32,
    pub confidence: f32,
}

// serde 默认也接受结构体的位置数组，降级到纯 JSON 后仍要求对象，防止错位。
pub(crate) struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON 对象")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Fields(std::marker::PhantomData))
    }
}

// 直接反序列化到固定字段，拒绝重复键和多余字段。错误说明不回显原始 JSON 或输入片段。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Characters {
    characters: Vec<Object<Character>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Character {
    name: String,
    aliases: Vec<String>,
    gender: String,
    age: String,
    description: String,
}

pub fn parse_roster(json: &str) -> Result<Vec<RosterEntry>, String> {
    entries(parse_output::<Characters>(json)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    who: Who,
    new: Vec<Object<Character>>,
    doubt: Vec<usize>,
    mood: Vec<Object<Mood>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mood {
    d: usize,
    e: String,
    i: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settled {
    who: Who,
    doubt: Vec<usize>,
}

/// 按书写顺序保留每个键，重复或多余的编号查得出来。
struct Who(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Who {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Pairs;
        impl<'de> serde::de::Visitor<'de> for Pairs {
            type Value = Who;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON 对象")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Who, A::Error> {
                let mut out = Vec::new();
                while let Some(pair) = map.next_entry()? {
                    out.push(pair);
                }
                Ok(Who(out))
            }
        }
        d.deserialize_map(Pairs)
    }
}

impl Who {
    /// 恰好是 `lines` 这些编号，每个一次；返回与 `lines` 同序的名字。
    fn names(self, lines: impl Iterator<Item = usize>) -> Result<Vec<String>, String> {
        let mut left: std::collections::HashMap<String, String> = Default::default();
        for (k, v) in self.0 {
            if left.insert(k, v).is_some() {
                return Err("who 里有重复的台词编号".into());
            }
        }
        let names = lines
            .map(|n| {
                left.remove(&line_key(n))
                    .ok_or_else(|| format!("who 里缺少 D{n}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !left.is_empty() {
            return Err("who 里有多余的台词编号".into());
        }
        Ok(names)
    }
}

/// 一次判定里模型没有标为拿不准的句子。
pub(crate) const SURE: f32 = 0.9;
/// 拿不准的句子：低于审核阈值。
pub(crate) const DOUBTFUL: f32 = 0.5;
const DEFAULT_INTENSITY: f32 = 0.5;

/// 一次判定的应答：新人与逐句结果。说话人要是登记过的，或者 `accepts` 认可的名字。
/// 语气只是附带信息，写错的一项按平静处理，不影响说话人。
pub(crate) fn parse_open_lines(
    json: &str,
    n: usize,
    max_new: usize,
    accepts: impl Fn(&str) -> bool,
) -> Result<(Vec<RosterEntry>, Vec<Verdict>), String> {
    let Open {
        who,
        new,
        doubt,
        mood,
    } = parse_output(json)?;
    if new.len() > max_new {
        return Err("新登记的人超出上限".into());
    }
    let new = entries(Characters { characters: new })?;
    if new.iter().any(|e| crate::prompt::is_reserved_name(&e.name)) {
        return Err("新登记的人不能用保留名".into());
    }
    let mut out = Vec::with_capacity(n);
    for (i, speaker) in who.names(1..=n)?.into_iter().enumerate() {
        let d = i + 1;
        if !valid_name(&speaker) || !(new.iter().any(|e| e.name == speaker) || accepts(&speaker)) {
            return Err(format!("D{d} 的说话人不在说话人列表里，也没有登记"));
        }
        let (emotion, intensity) = mood
            .iter()
            .find(|Object(m)| m.d == d && (0.0..=1.0).contains(&m.i))
            .and_then(|Object(m)| Some((Emotion::parse(&m.e).ok()?, m.i as f32)))
            .unwrap_or((Emotion::Neutral, DEFAULT_INTENSITY));
        out.push(Verdict {
            speaker,
            emotion,
            intensity,
            confidence: if doubt.contains(&d) { DOUBTFUL } else { SURE },
        });
    }
    Ok((new, out))
}

/// 复核的应答：与 `open` 同序的（名字，是否仍拿不准）。名字由调用方核对。
pub(crate) fn parse_settled(json: &str, open: &[usize]) -> Result<Vec<(String, bool)>, String> {
    let Settled { who, doubt } = parse_output(json)?;
    let names = who.names(open.iter().copied())?;
    Ok(names
        .into_iter()
        .zip(open)
        .map(|(name, d)| (name, doubt.contains(d)))
        .collect())
}

fn entries(root: Characters) -> Result<Vec<RosterEntry>, String> {
    if root.characters.len() > MAX_NAMES {
        return Err("角色数量超出上限".into());
    }
    let mut seen = std::collections::HashSet::new();
    root.characters
        .into_iter()
        .enumerate()
        .map(|(i, Object(item))| {
            let at = format!("characters 第 {} 项", i + 1);
            if !valid_name(&item.name) || !seen.insert(crate::normalize_name(&item.name)) {
                return Err(format!("{at}姓名为空、重复、过长或含控制字符"));
            }
            if item.aliases.len() > MAX_ALIASES || item.aliases.iter().any(|a| !valid_name(a)) {
                return Err(format!("{at}别名为空、过多、过长或含控制字符"));
            }
            if !valid_field(&item.description, MAX_DESCRIPTION) {
                return Err(format!("{at}请用一行短语描述身份"));
            }
            let name = item.name.trim().to_owned();
            let mut keys = std::collections::HashSet::from([crate::normalize_name(&name)]);
            let aliases = item
                .aliases
                .into_iter()
                .filter(|s| keys.insert(crate::normalize_name(s)))
                .map(|s| s.trim().to_owned())
                .collect();
            Ok(RosterEntry {
                person_id: None,
                name,
                aliases,
                gender: Gender::parse(&item.gender).map_err(|_| format!("{at}的 gender 不合法"))?,
                age: AgeGroup::parse(&item.age).map_err(|_| format!("{at}的 age 不合法"))?,
                description: item.description.trim().to_owned(),
                existing_id: None,
                first_seen_segment: None,
            })
        })
        .collect()
}

pub(crate) fn parse_output<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, String> {
    if json.len() > 2 * 1024 * 1024 {
        return Err("模型输出超出长度限制".into());
    }
    serde_json::from_str::<Object<T>>(json)
        .map(|v| v.0)
        .map_err(|_| "输出不是符合指定字段和类型的 JSON".into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rows<T> {
    lines: Vec<T>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    speaker: String,
    emotion: String,
    intensity: f64,
    confidence: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShortRow {
    s: String,
    e: String,
    i: f64,
    c: f64,
}

impl From<ShortRow> for Row {
    fn from(v: ShortRow) -> Self {
        Self {
            speaker: v.s,
            emotion: v.e,
            intensity: v.i,
            confidence: v.c,
        }
    }
}

pub fn parse_lines(json: &str, n: usize, speakers: &[String]) -> Result<Vec<Verdict>, String> {
    parse_lines_with_keys(json, n, speakers, false)
}

pub(crate) fn parse_lines_with_keys(
    json: &str,
    n: usize,
    speakers: &[String],
    short: bool,
) -> Result<Vec<Verdict>, String> {
    let items: Vec<Row> = if short {
        parse_output::<Rows<Object<ShortRow>>>(json)?
            .lines
            .into_iter()
            .map(|Object(v)| v.into())
            .collect()
    } else {
        parse_output::<Rows<Object<Row>>>(json)?
            .lines
            .into_iter()
            .map(|v| v.0)
            .collect()
    };
    verdicts(items, n, |s| speakers.iter().any(|v| v == s))
}

fn verdicts(
    items: Vec<Row>,
    n: usize,
    accepts: impl Fn(&str) -> bool,
) -> Result<Vec<Verdict>, String> {
    if items.len() != n {
        return Err(format!(
            "lines 有 {} 项，必须恰好 {n} 项（与台词一一对应）",
            items.len()
        ));
    }
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let at = format!("lines 第 {} 项（D{}）", i + 1, i + 1);
            if !valid_name(&item.speaker) || !accepts(&item.speaker) {
                return Err(format!("{at}的 speaker 不在说话人列表里，请勿使用其他称呼"));
            }
            if !(0.0..=1.0).contains(&item.intensity) || !(0.0..=1.0).contains(&item.confidence) {
                return Err(format!("{at}的强度和置信度必须在 0 到 1 之间"));
            }
            Ok(Verdict {
                speaker: item.speaker,
                emotion: Emotion::parse(&item.emotion)
                    .map_err(|_| format!("{at}的 emotion 不合法"))?,
                intensity: item.intensity as f32,
                confidence: item.confidence as f32,
            })
        })
        .collect()
}
