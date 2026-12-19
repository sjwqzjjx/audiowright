// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 文档序列 + 目录 → 卷章。EPUB、MOBI、PDF 共用：按阅读顺序把块（段落、图片、锚点、结构语义）
//! 分给目录节点，再按目录顺序建卷和章。

use super::assemble::{CutPoints, PlanNode, Target, same_title};
use super::path::{Location, resolve};
use super::xhtml::Block;
use crate::ChapterKind;
use crate::build::BookBuilder;

/// 第一个目录项之前的正文归到这个前置章。
pub(crate) const PREFACE_TITLE: &str = "正文前";

/// 每个目录节点收集到的正文、图片和结构语义。
#[derive(Default, Clone)]
pub(crate) struct Collected {
    pub paragraphs: Vec<String>,
    /// 图片在包内的完整路径（卷封面用第一张）。
    pub images: Vec<String>,
    pub semantic: Option<ChapterKind>,
}

/// 按阅读顺序接收块，分给目录节点。
pub(crate) struct Collector {
    cuts: CutPoints,
    collected: Vec<Collected>,
    preface: Collected,
    current: Target,
}

impl Collector {
    pub fn new(plan: &[PlanNode], toc_file: &str) -> Self {
        Self {
            cuts: CutPoints::new(plan, toc_file),
            collected: vec![Collected::default(); plan.len()],
            preface: Collected::default(),
            current: Target::Preface,
        }
    }

    /// 目录指向这个文件的锚点 id（解析 XHTML 时只报告这些）。
    pub fn anchors_in(&self, file: &str) -> std::collections::HashSet<String> {
        self.cuts.anchors_in(file)
    }

    /// 开始读一个文件：目录指向文件开头时切到对应节点。
    pub fn start_file(&mut self, file: &str) {
        if let Some(i) = self.cuts.at(file, None) {
            self.current = Target::Plan(i);
        }
    }

    pub fn push(&mut self, file: &str, block: Block) {
        if let Block::Anchor(id) = &block {
            if let Some(i) = self.cuts.at(file, Some(id)) {
                self.current = Target::Plan(i);
            }
            return;
        }
        let slot = match self.current {
            Target::Plan(i) => &mut self.collected[i],
            Target::Preface => &mut self.preface,
        };
        match block {
            Block::Para(p) => slot.paragraphs.push(p),
            Block::Image(src) => slot.images.push(resolve(file, &src).0),
            // 还没有正文时才算这一章的结构语义；后出现的（更内层的 section）覆盖先出现的（body）
            Block::Semantic(kind) if slot.paragraphs.is_empty() => slot.semantic = Some(kind),
            Block::Semantic(_) | Block::Heading(_) | Block::Anchor(_) => {}
        }
    }

    /// guide / landmarks：目录节点指向的位置有声明时作为结构语义（epub:type 优先）。
    pub fn apply_landmarks(
        &mut self,
        plan: &[PlanNode],
        toc_file: &str,
        landmarks: &[(Location, ChapterKind)],
    ) {
        for (node, c) in plan.iter().zip(self.collected.iter_mut()) {
            let href = match node {
                PlanNode::Volume { href, .. } | PlanNode::Chapter { href, .. } => href,
            };
            let Some(href) = href else { continue };
            let loc = resolve(toc_file, href);
            let hit = landmarks
                .iter()
                .find(|(l, _)| *l == loc || (l.1.is_none() && l.0 == loc.0 && loc.1.is_none()));
            if let (Some((_, kind)), None) = (hit, c.semantic) {
                c.semantic = Some(*kind);
            }
        }
    }

    pub fn finish(self) -> (Vec<Collected>, Collected) {
        (self.collected, self.preface)
    }
}

/// 按目录顺序建卷和章。卷自身的正文建成卷下第一章（计划 R3），第一张图作卷封面。
pub(crate) fn emit(
    builder: &mut BookBuilder,
    plan: &[PlanNode],
    collected: Vec<Collected>,
    preface: Collected,
    read_image: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) {
    if !preface.paragraphs.is_empty() {
        let n = count(&preface.images);
        let id = builder.add_chapter(PREFACE_TITLE, None, None, preface.paragraphs);
        builder.mark_front(id);
        builder.add_images(id, n);
    }
    let mut volume_ids: Vec<Option<u32>> = vec![None; plan.len()];
    for (i, (node, c)) in plan.iter().zip(collected).enumerate() {
        let n = count(&c.images);
        let id = match node {
            PlanNode::Volume { title, href } => {
                let cover = c.images.first().and_then(|p| read_image(p));
                let vid = builder.add_volume(title, href.clone(), cover);
                volume_ids[i] = Some(vid);
                if c.paragraphs.is_empty() {
                    continue;
                }
                builder.add_chapter(title, Some(vid), href.clone(), dedup(title, c.paragraphs))
            }
            PlanNode::Chapter {
                title,
                href,
                volume,
            } => {
                let parent = volume.and_then(|v| volume_ids[v]);
                builder.add_chapter(title, parent, href.clone(), dedup(title, c.paragraphs))
            }
        };
        if let Some(kind) = c.semantic {
            builder.set_semantic(id, kind);
        }
        builder.add_images(id, n);
    }
}

fn count(images: &[String]) -> u32 {
    u32::try_from(images.len()).unwrap_or(u32::MAX)
}

/// 正文首段和章标题相同就去掉，避免标题读两遍。
pub(crate) fn dedup(title: &str, mut paragraphs: Vec<String>) -> Vec<String> {
    if paragraphs.first().is_some_and(|p| same_title(p, title)) {
        paragraphs.remove(0);
    }
    paragraphs
}
