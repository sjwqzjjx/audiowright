// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 把目录拍平成“卷 → 章”两层，再按 spine 顺序把正文分给各章。

use std::collections::{HashMap, HashSet};

use super::path::{Location, resolve};
use super::toc::TocEntry;

/// 拍平后的目录节点（阅读顺序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanNode {
    Volume {
        title: String,
        href: Option<String>,
    },
    Chapter {
        title: String,
        href: Option<String>,
        volume: Option<usize>,
    },
}

/// 目录拍平：第一层有子项 → 卷；三层及以上时前两层标题拼成卷名（“部 · 卷”），
/// 第三层是章，更深的并进章（不建节点，正文自然归到它所在的章）。
pub fn flatten(entries: &[TocEntry]) -> Vec<PlanNode> {
    let mut plan = Vec::new();
    for e in entries {
        match e.depth() {
            1 => plan.push(chapter(e, None)),
            2 => {
                let v = push_volume(&mut plan, e.title.clone(), e.href.clone());
                plan.extend(e.children.iter().map(|c| chapter(c, Some(v))));
            }
            _ => flatten_deep(&mut plan, e),
        }
    }
    plan
}

fn chapter(e: &TocEntry, volume: Option<usize>) -> PlanNode {
    PlanNode::Chapter {
        title: e.title.clone(),
        href: e.href.clone(),
        volume,
    }
}

fn push_volume(plan: &mut Vec<PlanNode>, title: String, href: Option<String>) -> usize {
    plan.push(PlanNode::Volume { title, href });
    plan.len() - 1
}

fn flatten_deep(plan: &mut Vec<PlanNode>, e: &TocEntry) {
    let mut own_href = e.href.clone();
    let mut leaf_volume: Option<usize> = None;
    for c in &e.children {
        if c.children.is_empty() {
            let v = match leaf_volume {
                Some(v) => v,
                None => {
                    let v = push_volume(plan, e.title.clone(), own_href.take());
                    leaf_volume = Some(v);
                    v
                }
            };
            plan.push(chapter(c, Some(v)));
        } else {
            let title = format!("{} · {}", e.title, c.title);
            let href = own_href.take().or_else(|| c.href.clone());
            let v = push_volume(plan, title, href);
            leaf_volume = None;
            plan.extend(c.children.iter().map(|g| chapter(g, Some(v))));
        }
    }
}

/// 正文归属：卷自身的页（封面、卷首语）或某一章。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Plan(usize),
    /// 第一个目录项之前的内容。
    Preface,
}

/// 目录项指向的位置 → 目录节点。同一位置被多次指向时取第一个；
/// 例外：卷和它自己的子章指向同一位置（卷没有单独的卷首页）时给子章，
/// 否则第一章的正文会归到卷下、章标题丢失。
pub struct CutPoints {
    map: HashMap<Location, usize>,
    anchors: HashMap<String, HashSet<String>>,
}

impl CutPoints {
    pub fn new(plan: &[PlanNode], toc_file: &str) -> Self {
        let mut map = HashMap::new();
        let mut anchors: HashMap<String, HashSet<String>> = HashMap::new();
        for (i, node) in plan.iter().enumerate() {
            let href = match node {
                PlanNode::Volume { href, .. } | PlanNode::Chapter { href, .. } => href,
            };
            let Some(href) = href else { continue };
            let loc = resolve(toc_file, href);
            if let Some(frag) = &loc.1 {
                anchors
                    .entry(loc.0.clone())
                    .or_default()
                    .insert(frag.clone());
            }
            match map.get(&loc) {
                Some(&prev) if is_own_child(plan, prev, node) => {
                    map.insert(loc, i);
                }
                Some(_) => {}
                None => {
                    map.insert(loc, i);
                }
            }
        }
        Self { map, anchors }
    }

    pub fn at(&self, file: &str, anchor: Option<&str>) -> Option<usize> {
        self.map
            .get(&(file.to_string(), anchor.map(str::to_string)))
            .copied()
    }

    pub fn anchors_in(&self, file: &str) -> HashSet<String> {
        self.anchors.get(file).cloned().unwrap_or_default()
    }
}

/// `node` 是否是第 `volume` 个节点（必须是卷）的子章。
fn is_own_child(plan: &[PlanNode], volume: usize, node: &PlanNode) -> bool {
    matches!(plan.get(volume), Some(PlanNode::Volume { .. }))
        && matches!(node, PlanNode::Chapter { volume: Some(v), .. } if *v == volume)
}

/// 去掉空白后比较：正文首段和章标题相同就去掉。
pub fn same_title(a: &str, b: &str) -> bool {
    let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    strip(a) == strip(b)
}
