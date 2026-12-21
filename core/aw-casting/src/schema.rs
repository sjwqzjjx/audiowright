// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 两步约束的 schema（固定字段顺序的原样字符串，见 M0 ④）与本地校验。
//! 校验错误是给模型看的中文说明，重试时附在提示词后面。

use aw_project::{AgeGroup, Emotion, Gender};
use serde_json::Value;

use crate::RosterEntry;

/// 第 1 步：本批开口说话的角色，最多 `max_characters` 个（本批台词句数：说话的角色不会更多）。
/// 数组设上限，小模型反复列同一批角色时也会停下，不会一直写到 maxTokens。
pub fn roster_schema(max_characters: usize) -> String {
    format!(
        concat!(
            r#"{{"type":"object","additionalProperties":false,"required":["characters"],"#,
            r#""properties":{{"characters":{{"type":"array","maxItems":{max},"items":{{"type":"object","#,
            r#""additionalProperties":false,"required":["name","aliases","gender","age","description"],"#,
            r#""properties":{{"name":{{"type":"string"}},"aliases":{{"type":"array","items":{{"type":"string"}}}},"#,
            r#""gender":{{"enum":{genders}}},"age":{{"enum":{ages}}},"description":{{"type":"string"}}}}}}}}}}}}"#
        ),
        max = max_characters.max(1),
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

fn parse_root(json: &str) -> Result<Value, String> {
    serde_json::from_str(json).map_err(|e| format!("输出不是合法的 JSON：{e}"))
}

fn str_field<'a>(item: &'a Value, key: &str, at: &str) -> Result<&'a str, String> {
    item.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{at}缺少字符串字段 {key}"))
}

fn unit_field(item: &Value, key: &str, at: &str) -> Result<f32, String> {
    let v = item
        .get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("{at}缺少数值字段 {key}"))?;
    if !(0.0..=1.0).contains(&v) {
        return Err(format!("{at}的 {key} 是 {v}，必须在 0 到 1 之间"));
    }
    Ok(v as f32)
}

/// 校验第 1 步输出。
pub fn parse_roster(json: &str) -> Result<Vec<RosterEntry>, String> {
    let root = parse_root(json)?;
    let items = root
        .get("characters")
        .and_then(Value::as_array)
        .ok_or("缺少 characters 数组")?;
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let at = format!("characters 第 {} 项", i + 1);
            let name = str_field(item, "name", &at)?.trim().to_string();
            if name.is_empty() {
                return Err(format!("{at}的 name 是空的"));
            }
            let raw = item
                .get("aliases")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{at}缺少 aliases 数组"))?;
            if raw.len() > 24 || raw.iter().any(|v| !v.is_string()) {
                return Err(format!("{at}别名必须是至多 24 个字符串"));
            }
            let aliases: Vec<String> = raw
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && *s != name)
                .collect();
            if name.chars().count() > 96
                || name.chars().any(char::is_control)
                || aliases
                    .iter()
                    .any(|a| a.chars().count() > 96 || a.chars().any(char::is_control))
            {
                return Err(format!("{at}姓名或别名过长、过多或含控制字符"));
            }
            let gender = Gender::parse(str_field(item, "gender", &at)?)
                .map_err(|_| format!("{at}的 gender 不合法"))?;
            let age = AgeGroup::parse(str_field(item, "age", &at)?)
                .map_err(|_| format!("{at}的 age 不合法"))?;
            let description = str_field(item, "description", &at)?.trim().to_string();
            if description.chars().count() > 320 || description.chars().any(char::is_control) {
                return Err(format!("{at}请用一行短语描述身份"));
            }
            Ok(RosterEntry {
                name,
                aliases,
                gender,
                age,
                description,
                existing_id: None,
                first_seen_segment: None,
            })
        })
        .collect()
}

/// 校验第 2 步输出：长度恰好 `n`、speaker 在列表里、emotion 合法、数值在 0–1。
pub fn parse_lines(json: &str, n: usize, speakers: &[String]) -> Result<Vec<Verdict>, String> {
    parse_lines_with_keys(json, n, speakers, false)
}

pub(crate) fn parse_lines_with_keys(
    json: &str,
    n: usize,
    speakers: &[String],
    short: bool,
) -> Result<Vec<Verdict>, String> {
    let [s, e, i_key, c] = keys(short);
    let root = parse_root(json)?;
    let items = root
        .get("lines")
        .and_then(Value::as_array)
        .ok_or("缺少 lines 数组")?;
    if items.len() != n {
        return Err(format!(
            "lines 有 {} 项，必须恰好 {n} 项（与台词一一对应）",
            items.len()
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let at = format!("lines 第 {} 项（D{}）", i + 1, i + 1);
            let speaker = str_field(item, s, &at)?;
            if !speakers.iter().any(|s| s == speaker) {
                return Err(format!("{at}的 speaker“{speaker}”不在说话人列表里"));
            }
            let emotion = Emotion::parse(str_field(item, e, &at)?)
                .map_err(|_| format!("{at}的 emotion 不合法"))?;
            Ok(Verdict {
                speaker: speaker.to_string(),
                emotion,
                intensity: unit_field(item, i_key, &at)?,
                confidence: unit_field(item, c, &at)?,
            })
        })
        .collect()
}
