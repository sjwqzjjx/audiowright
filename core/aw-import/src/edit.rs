// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 预览编辑：全是纯函数，返回新的导入结果（段落表共享，不复制），原结果不变。

use thiserror::Error;

use crate::classify::classify_title;
use crate::stats::recompute;
use crate::{ChapterKind, ImportPreview, ImportedBook, NodeKind, PreviewNode};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EditError {
    #[error("找不到节点 {0}")]
    NoSuchNode(u32),
    #[error("{0}")]
    Invalid(String),
}

type EditResult = Result<ImportedBook, EditError>;

fn index_of(p: &ImportPreview, id: u32) -> Result<usize, EditError> {
    p.nodes
        .iter()
        .position(|n| n.id == id)
        .ok_or(EditError::NoSuchNode(id))
}

fn invalid(msg: &str) -> EditError {
    EditError::Invalid(msg.to_string())
}

fn next_id(nodes: &[PreviewNode]) -> u32 {
    nodes
        .iter()
        .map(|n| n.id)
        .max()
        .map_or(0, |m| m.saturating_add(1))
}

/// 用新的节点表生成新结果，并重算统计。
fn with_nodes(book: &ImportedBook, nodes: Vec<PreviewNode>) -> ImportedBook {
    let preview = ImportPreview {
        nodes,
        ..book.preview.clone()
    };
    ImportedBook {
        preview: recompute(&preview, &book.paragraphs),
        paragraphs: book.paragraphs.clone(),
    }
}

/// 章并进上一章（标题保留上一章的）。
pub fn merge_into_previous(book: &ImportedBook, node: u32) -> EditResult {
    let nodes = &book.preview.nodes;
    let i = index_of(&book.preview, node)?;
    if nodes[i].kind != NodeKind::Chapter {
        return Err(invalid("只能合并章，不能合并卷"));
    }
    let prev = nodes[..i]
        .iter()
        .rposition(|n| n.kind == NodeKind::Chapter)
        .ok_or_else(|| invalid("这是第一章，前面没有可以合并的章"))?;
    if nodes[prev].paragraphs.end != nodes[i].paragraphs.start {
        return Err(invalid("两章的正文不相连，不能合并"));
    }
    let mut out = nodes.clone();
    out[prev].paragraphs.end = nodes[i].paragraphs.end;
    out.remove(i);
    Ok(with_nodes(book, out))
}

/// 从章内第 `paragraph_index` 段（从 0 起，必须在 1..段数 之间）起拆出新章，放在原章之后。
pub fn split_at(
    book: &ImportedBook,
    node: u32,
    paragraph_index: u32,
    new_title: &str,
) -> EditResult {
    let nodes = &book.preview.nodes;
    let i = index_of(&book.preview, node)?;
    let n = &nodes[i];
    let title = new_title.trim();
    if n.kind != NodeKind::Chapter {
        return Err(invalid("只能拆分章"));
    }
    if title.is_empty() {
        return Err(invalid("新章标题不能为空"));
    }
    let len = n.paragraphs.end - n.paragraphs.start;
    if paragraph_index == 0 || paragraph_index >= len {
        return Err(invalid("拆分位置必须在章的第一段之后、最后一段之内"));
    }
    let cut = n.paragraphs.start + paragraph_index;
    let kind = classify_title(title);
    let new = PreviewNode {
        id: next_id(nodes),
        title: title.to_string(),
        chapter_kind: kind,
        narrate: kind == ChapterKind::Body,
        maybe_front: false,
        source_ref: None,
        paragraphs: cut..n.paragraphs.end,
        ..n.clone()
    };
    let mut out = nodes.clone();
    out[i].paragraphs.end = cut;
    out.insert(i + 1, new);
    Ok(with_nodes(book, out))
}

/// 改节点类型。卷 → 章：它下面的章提升到同级，它自己成为空章；
/// 章 → 卷：它的正文成为卷下同名第一章，后面直到下一个卷的章都归它。
pub fn set_kind(book: &ImportedBook, node: u32, kind: NodeKind) -> EditResult {
    let i = index_of(&book.preview, node)?;
    let nodes = &book.preview.nodes;
    if nodes[i].kind == kind {
        return Ok(book.clone());
    }
    let out = match kind {
        NodeKind::Chapter => volume_to_chapter(nodes, i),
        NodeKind::Volume => chapter_to_volume(nodes, i),
    };
    Ok(with_nodes(book, out))
}

fn volume_to_chapter(nodes: &[PreviewNode], i: usize) -> Vec<PreviewNode> {
    let id = nodes[i].id;
    let kind = classify_title(&nodes[i].title);
    nodes
        .iter()
        .map(|n| match n {
            n if n.id == id => PreviewNode {
                kind: NodeKind::Chapter,
                chapter_kind: kind,
                narrate: kind == ChapterKind::Body,
                cover: None,
                ..n.clone()
            },
            n if n.parent == Some(id) => PreviewNode {
                parent: None,
                ..n.clone()
            },
            n => n.clone(),
        })
        .collect()
}

fn chapter_to_volume(nodes: &[PreviewNode], i: usize) -> Vec<PreviewNode> {
    let old = &nodes[i];
    let volume = PreviewNode {
        kind: NodeKind::Volume,
        parent: None,
        chapter_kind: ChapterKind::Body,
        narrate: true,
        paragraphs: old.paragraphs.start..old.paragraphs.start,
        ..old.clone()
    };
    let first = PreviewNode {
        id: next_id(nodes),
        parent: Some(old.id),
        ..old.clone()
    };
    let mut out: Vec<PreviewNode> = nodes[..i].to_vec();
    out.push(volume);
    out.push(first);
    let mut adopting = true;
    for n in &nodes[i + 1..] {
        adopting = adopting && n.kind == NodeKind::Chapter;
        let parent = if adopting { Some(old.id) } else { n.parent };
        out.push(PreviewNode {
            parent,
            ..n.clone()
        });
    }
    out
}

/// 勾选是否朗读。对卷操作时连同它下面的章一起改。
pub fn set_narrate(book: &ImportedBook, node: u32, narrate: bool) -> EditResult {
    index_of(&book.preview, node)?;
    let out = book
        .preview
        .nodes
        .iter()
        .map(|n| {
            if n.id == node || n.parent == Some(node) {
                PreviewNode {
                    narrate,
                    ..n.clone()
                }
            } else {
                n.clone()
            }
        })
        .collect();
    Ok(with_nodes(book, out))
}

/// 改标题（去掉首尾空白，不能为空）。
pub fn rename(book: &ImportedBook, node: u32, title: &str) -> EditResult {
    index_of(&book.preview, node)?;
    let title = title.trim();
    if title.is_empty() {
        return Err(invalid("标题不能为空"));
    }
    let out = book
        .preview
        .nodes
        .iter()
        .map(|n| {
            if n.id == node {
                PreviewNode {
                    title: title.to_string(),
                    ..n.clone()
                }
            } else {
                n.clone()
            }
        })
        .collect();
    Ok(with_nodes(book, out))
}
