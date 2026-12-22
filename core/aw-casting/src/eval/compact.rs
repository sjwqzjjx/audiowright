// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 仅供离线试验。批号和行号来自输入清单，不能根据响应补齐或重排。

use crate::{RosterEntry, Verdict, normalize_name, parse_lines, parse_roster};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub enum Format {
    Short,
    Tuple,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<T> {
    b: u64,
    new: Vec<Value>,
    lines: Vec<T>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Short {
    id: u64,
    s: usize,
    e: String,
    i: f64,
    c: f64,
}

type Tuple = (u64, usize, String, f64, f64);

/// 角色 ID 从 1 起，先已有角色、后新人。只有新人带完整资料，禁止与原名单或彼此重名。
pub fn decode(
    format: Format,
    raw: &str,
    batch: u64,
    ids: &[u64],
    known: &[String],
) -> Result<(Vec<RosterEntry>, Vec<Verdict>), String> {
    if raw.len() > 2 * 1024 * 1024 {
        return Err("紧凑回复超长".into());
    }
    let reply = match format {
        Format::Short => serde_json::from_str::<Reply<Short>>(raw).map(|r| Reply {
            b: r.b,
            new: r.new,
            lines: r
                .lines
                .into_iter()
                .map(|v| (v.id, v.s, v.e, v.i, v.c))
                .collect(),
        }),
        Format::Tuple => serde_json::from_str::<Reply<Tuple>>(raw),
    }
    .map_err(|e| format!("紧凑结构错误：{e}"))?;
    if reply.b != batch || reply.lines.len() != ids.len() || reply.new.len() > ids.len() {
        return Err("批号、行数或新人数不符".into());
    }
    let new = parse_roster(&json!({"characters":reply.new}).to_string())?;
    let mut names = known.to_vec();
    names.extend(new.iter().map(|r| r.name.clone()));
    let mut unique = HashSet::new();
    for name in &names {
        let key = normalize_name(name);
        if key.is_empty() || !unique.insert(key) {
            return Err("角色 ID 表不唯一或含空名".into());
        }
    }
    for alias in new.iter().flat_map(|e| &e.aliases) {
        if !unique.insert(normalize_name(alias)) {
            return Err("新人别名与角色或其他别名冲突".into());
        }
    }
    let mut seen = HashSet::new();
    let mut lines = Vec::with_capacity(ids.len());
    for (&expected, (id, s, e, i, c)) in ids.iter().zip(reply.lines) {
        if expected != id || !seen.insert(id) {
            return Err("行号重复、错序或越界".into());
        }
        let speaker = s
            .checked_sub(1)
            .and_then(|j| names.get(j))
            .ok_or("角色 ID 越界")?;
        lines.push(json!({"speaker":speaker,"emotion":e,"intensity":i,"confidence":c}));
    }
    let verdicts = parse_lines(&json!({"lines":lines}).to_string(), ids.len(), &names)?;
    Ok((new, verdicts))
}
