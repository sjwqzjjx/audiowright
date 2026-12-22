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

/// 第 1 步：本批开口说话的角色，最多 `max_characters` 个（本批台词句数：说话的角色不会更多）。
/// 数组设上限，小模型反复列同一批角色时也会停下，不会一直写到 maxTokens。
pub fn roster_schema(max_characters: usize) -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["characters"],"#,
            r#""properties":{{"characters":{{"type":"array","maxItems":{max},"items":{{"type":"object","#,
            r#""additionalProperties":false,"required":["name","aliases","gender","age","description"],"#,
            r#""properties":{{"name":{{"type":"string","minLength":1,"maxLength":{name}}},"aliases":{{"type":"array","maxItems":{aliases},"items":{{"type":"string","minLength":1,"maxLength":{name}}}}},"#,
            r#""gender":{{"enum":{genders}}},"age":{{"enum":{ages}}},"description":{{"type":"string","maxLength":{description}}}}}}}}}}}}}"#
        ),
        max = max_characters.min(MAX_NAMES),
        name = MAX_NAME,
        aliases = MAX_ALIASES,
        description = MAX_DESCRIPTION,
        genders = enum_list(Gender::ALL.iter().map(|g| g.as_str())),
        ages = enum_list(AgeGroup::ALL.iter().map(|a| a.as_str())),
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
    let root: Characters = parse_output(json)?;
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
            .map(|Object(v)| Row {
                speaker: v.s,
                emotion: v.e,
                intensity: v.i,
                confidence: v.c,
            })
            .collect()
    } else {
        parse_output::<Rows<Object<Row>>>(json)?
            .lines
            .into_iter()
            .map(|v| v.0)
            .collect()
    };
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
            if !valid_name(&item.speaker) || !speakers.contains(&item.speaker) {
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
