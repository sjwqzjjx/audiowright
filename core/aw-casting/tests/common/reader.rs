// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 会“读”的假模型：角色表照抄说话标签，逐句按标签在可选说话人里找名字；
//! 整理档案按测试给的规则回答。用来端到端验证跨章身份。

use std::collections::HashMap;

use aw_cloud::LlmJsonRequest;
use serde_json::{Value, json};

use super::{FakeLlm, items_wanted};

/// 对一个写法的回答：（kind，主名，别名）。
pub type Who = (&'static str, &'static str, &'static [&'static str]);

/// 档案的标准答案。没列出的写法按 other、different、无揭晓回答。
#[derive(Clone, Default)]
pub struct Truth {
    pub people: HashMap<&'static str, Who>,
    /// （A，B）→ same / disguise，不分先后。
    pub links: HashMap<(&'static str, &'static str), &'static str>,
    /// 名字 → 称呼指他的片段编号。
    pub reveals: HashMap<&'static str, &'static [usize]>,
}

impl Truth {
    pub fn people(names: &[&'static str]) -> Self {
        Self {
            people: names
                .iter()
                .map(|n| (*n, ("person", *n, &[] as &[&str])))
                .collect(),
            ..Default::default()
        }
    }

    pub fn is(mut self, surface: &'static str, who: Who) -> Self {
        self.people.insert(surface, who);
        self
    }

    pub fn link(mut self, a: &'static str, b: &'static str, verdict: &'static str) -> Self {
        self.links.insert((a, b), verdict);
        self
    }

    pub fn reveal(mut self, name: &'static str, picked: &'static [usize]) -> Self {
        self.reveals.insert(name, picked);
        self
    }

    pub fn answer(&self, req: &LlmJsonRequest) -> String {
        let items = numbered(&req.user);
        assert_eq!(items.len(), items_wanted(req), "{}", req.user);
        match req.schema_name.as_str() {
            "dossier_people" => {
                let of = |s: &String| {
                    let (kind, name, aliases) =
                        self.people
                            .get(s.as_str())
                            .copied()
                            .unwrap_or(("other", "无", &[]));
                    json!({"kind":kind,"name":name,"aliases":aliases,"gender":"unknown","age":"unknown","description":""})
                };
                json!({"people": items.iter().map(of).collect::<Vec<_>>()}).to_string()
            }
            "dossier_links" => {
                let of = |s: &String| {
                    let (a, b) = s.split_once('　').unwrap();
                    let (a, b) = (&a["A＝".len()..], &b["B＝".len()..]);
                    let hit =
                        |(k, _): &(&(&str, &str), &&'static str)| **k == (a, b) || **k == (b, a);
                    self.links.iter().find(hit).map_or("different", |(_, v)| *v)
                };
                json!({"links": items.iter().map(of).collect::<Vec<_>>()}).to_string()
            }
            _ => {
                let of = |s: &String| {
                    let name = s
                        .trim_start_matches("名字：")
                        .trim_start_matches("Name: ")
                        .split(['；', ';'])
                        .next()
                        .unwrap();
                    self.reveals.get(name).copied().unwrap_or_default().to_vec()
                };
                json!({"reveals": items.iter().map(of).collect::<Vec<_>>()}).to_string()
            }
        }
    }
}

/// “1. 内容”开头的各行。
pub fn numbered(user: &str) -> Vec<String> {
    user.lines()
        .filter_map(|l| {
            let (n, rest) = l.split_once(". ")?;
            n.parse::<u32>().ok().map(|_| rest.to_string())
        })
        .collect()
}

/// 每句台词前面的旁白标签：“某某说：”或“某某 said,”。
fn tagged(user: &str) -> Vec<Option<String>> {
    let mut out = Vec::new();
    let mut tag = None;
    for line in user.lines() {
        if line.starts_with('D') && line[1..].starts_with(|c: char| c.is_ascii_digit()) {
            out.push(tag.take());
        } else if !line.trim().is_empty() && !line.starts_with('【') {
            // 前文没有“[旁白]”标记，分批时标签可能留在前文里
            let text = line.split_once("] ").map_or(line, |(_, t)| t).trim();
            let name = text
                .strip_suffix("说：")
                .or_else(|| text.strip_suffix(" said,"));
            tag = name.map(|n| {
                n.rsplit(['。', '，', '”', '.'])
                    .next()
                    .unwrap_or(n)
                    .trim()
                    .to_string()
            });
        }
    }
    out
}

/// `{"D1": 名字, …}`，下标从 0 起。
fn numbered_lines(who: impl Iterator<Item = (usize, String)>) -> Value {
    let rows = who.map(|(i, name)| (format!("D{}", i + 1), Value::String(name)));
    Value::Object(rows.collect())
}

/// 一次判定。
pub fn is_at_once(req: &LlmJsonRequest) -> bool {
    req.schema_json.contains(r#""new":"#)
}

/// 一次判定后的复核。
pub fn is_settle(req: &LlmJsonRequest) -> bool {
    req.schema_json.contains(r#""who":"#) && !is_at_once(req)
}

/// 复核在问哪几句（台词编号从 1 起）。
pub fn open_lines(req: &LlmJsonRequest) -> Vec<usize> {
    let schema: Value = serde_json::from_str(&req.schema_json).unwrap();
    let keys = schema["properties"]["who"]["required"].as_array().unwrap();
    keys.iter()
        .map(|k| k.as_str().unwrap()[1..].parse().unwrap())
        .collect()
}

fn read(req: &LlmJsonRequest) -> String {
    let said = tagged(&req.user);
    if req.schema_name == "casting_roster" {
        let mut names: Vec<&String> = said.iter().flatten().collect();
        names.sort();
        names.dedup();
        let names: Vec<&str> = names.into_iter().map(String::as_str).collect();
        return super::roster_json(&names)
            .replace("male", "unknown")
            .replace("adult", "unknown");
    }
    // 可选说话人（名字和别名）
    let mut owner: HashMap<String, String> = HashMap::new();
    for v in req
        .user
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let Some(name) = v["name"].as_str() else {
            continue;
        };
        let more = v.as_object().unwrap().values().filter_map(Value::as_array);
        for a in more.flatten().filter_map(Value::as_str) {
            owner.entry(a.into()).or_insert_with(|| name.into());
        }
        owner.insert(name.into(), name.into());
        // “少年〔3-1〕”是本场的少年
        if let Some((bare, _)) = name.split_once('〔') {
            owner.insert(bare.into(), name.into());
        }
    }
    // 一次判定：名单外的人先登记，再写登记的名字
    if is_at_once(req) {
        let mut new: Vec<&String> = Vec::new();
        let picks: Vec<String> = said
            .iter()
            .map(|t| match t {
                None => "未知".into(),
                Some(t) => owner.get(t).cloned().unwrap_or_else(|| {
                    if !new.contains(&t) {
                        new.push(t);
                    }
                    t.clone()
                }),
            })
            .collect();
        let person = |n: &&String| json!({"name": n, "aliases": [], "gender": "unknown", "age": "unknown", "description": ""});
        return json!({
            "who": numbered_lines(picks.into_iter().enumerate()),
            "new": new.iter().map(person).collect::<Vec<_>>(),
            "doubt": [],
            "mood": [],
        })
        .to_string();
    }
    // 复核：标签写着谁就是谁，其余仍然不知道
    if is_settle(req) {
        let of = |t: &Option<String>| t.as_ref().and_then(|t| owner.get(t)).cloned();
        let open = open_lines(req).into_iter();
        let who = open.map(|d| (d - 1, of(&said[d - 1]).unwrap_or("未知".into())));
        return json!({"who": numbered_lines(who), "doubt": []}).to_string();
    }
    let short = req.schema_json.contains(r#""required":["s""#);
    let lines: Vec<&str> = said
        .iter()
        .map(|t| match t {
            Some(t) => owner
                .get(t)
                .map_or(if short { "[新角色]" } else { "未知" }, String::as_str),
            None => "未知",
        })
        .collect();
    if short {
        let row = |s: &&str| json!({"s": s, "e": "neutral", "i": 0.5, "c": 0.95});
        return json!({"lines": lines.iter().map(row).collect::<Vec<_>>()}).to_string();
    }
    super::lines_json(&lines)
}

impl FakeLlm {
    /// 直接按说话标签回答一次。
    pub fn read_now(req: &LlmJsonRequest) -> Result<String, aw_cloud::LlmError> {
        Ok(read(req))
    }

    /// 按 `truth` 整理档案，按说话标签判台词。
    pub fn reading(truth: Truth) -> Self {
        Self::scripted(vec![])
            .with_fallback(Box::new(|req| Ok(read(req))))
            .with_dossier(Box::new(move |req| Ok(truth.answer(req))))
    }
}
