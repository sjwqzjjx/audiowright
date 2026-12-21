// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导入预览：只放卷章树、元数据和段落区间，不做分句。

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use aw_text::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    Epub,
    Txt,
    Markdown,
    Mobi,
    Azw3,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Volume,
    Chapter,
}

/// 正文 / 前置内容（作品信息、简介）/ 后置内容（后记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterKind {
    Body,
    Front,
    Back,
}

/// 卷章树上的一个节点。`nodes` 按阅读顺序排列；章的 `paragraphs` 是全局段落表里的连续区间，
/// 卷的区间为空。卷的字数和时长是子章之和。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewNode {
    pub id: u32,
    pub kind: NodeKind,
    pub parent: Option<u32>,
    pub title: String,
    pub chapter_kind: ChapterKind,
    pub narrate: bool,
    pub char_count: u32,
    pub est_duration_ms: u64,
    pub source_ref: Option<String>,
    pub paragraphs: Range<u32>,
    /// 卷封面（册首页的图片），只有卷才可能有。
    pub cover: Option<Vec<u8>>,
    /// 拿不准：留作正文，但可能是前置页（预览里提示用户）。
    pub maybe_front: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportWarning {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportPreview {
    pub source_path: PathBuf,
    pub format: SourceFormat,
    pub title: String,
    pub author: Option<String>,
    pub language: Lang,
    pub cover: Option<Vec<u8>>,
    pub has_volumes: bool,
    pub nodes: Vec<PreviewNode>,
    pub warnings: Vec<ImportWarning>,
}

impl ImportPreview {
    pub fn node(&self, id: u32) -> Option<&PreviewNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn chapters(&self) -> impl Iterator<Item = &PreviewNode> {
        self.nodes.iter().filter(|n| n.kind == NodeKind::Chapter)
    }
}

/// 解析结果：预览 + 全书段落（按阅读顺序）。段落由会话持有，不复制进 FFI。
#[derive(Debug, Clone)]
pub struct ImportedBook {
    pub preview: ImportPreview,
    pub paragraphs: Arc<Vec<String>>,
}

impl ImportedBook {
    /// 某章的段落。
    pub fn chapter_paragraphs(&self, node: &PreviewNode) -> &[String] {
        let start = (node.paragraphs.start as usize).min(self.paragraphs.len());
        let end = (node.paragraphs.end as usize).clamp(start, self.paragraphs.len());
        &self.paragraphs[start..end]
    }
}
