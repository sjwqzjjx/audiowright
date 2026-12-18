// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 构建预览：按阅读顺序追加卷和章，最后统一计算字数和时长。

use std::path::PathBuf;
use std::sync::Arc;

use aw_text::Lang;

use crate::classify::classify_title;
use crate::stats::recompute;
use crate::{
    ChapterKind, ImportPreview, ImportWarning, ImportedBook, NodeKind, PreviewNode, SourceFormat,
};

/// 书的元数据。
pub struct BookMeta {
    pub source_path: PathBuf,
    pub format: SourceFormat,
    pub title: String,
    pub author: Option<String>,
    pub language: Lang,
    pub cover: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct BookBuilder {
    nodes: Vec<PreviewNode>,
    paragraphs: Vec<String>,
    warnings: Vec<ImportWarning>,
}

impl BookBuilder {
    pub fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(ImportWarning {
            message: message.into(),
        });
    }

    fn next_id(&self) -> u32 {
        u32::try_from(self.nodes.len()).unwrap_or(u32::MAX)
    }

    fn para_index(&self) -> u32 {
        u32::try_from(self.paragraphs.len()).unwrap_or(u32::MAX)
    }

    pub fn add_volume(
        &mut self,
        title: &str,
        source_ref: Option<String>,
        cover: Option<Vec<u8>>,
    ) -> u32 {
        let id = self.next_id();
        let at = self.para_index();
        self.nodes.push(PreviewNode {
            id,
            kind: NodeKind::Volume,
            parent: None,
            title: title.trim().to_string(),
            chapter_kind: ChapterKind::Body,
            narrate: true,
            char_count: 0,
            est_duration_ms: 0,
            source_ref,
            paragraphs: at..at,
            cover,
        });
        id
    }

    /// 追加一章。没有正文时不建章，给出提示并返回 `None`。
    pub fn add_chapter(
        &mut self,
        title: &str,
        parent: Option<u32>,
        source_ref: Option<String>,
        paragraphs: Vec<String>,
    ) -> Option<u32> {
        let title = title.trim();
        if paragraphs.is_empty() {
            self.warn(format!("“{title}”没有正文，已忽略"));
            return None;
        }
        let id = self.next_id();
        let start = self.para_index();
        self.paragraphs.extend(paragraphs);
        let kind = classify_title(title);
        self.nodes.push(PreviewNode {
            id,
            kind: NodeKind::Chapter,
            parent,
            title: title.to_string(),
            chapter_kind: kind,
            narrate: kind == ChapterKind::Body,
            char_count: 0,
            est_duration_ms: 0,
            source_ref,
            paragraphs: start..self.para_index(),
            cover: None,
        });
        Some(id)
    }

    /// 把某章标成前置内容、默认不朗读。
    pub fn mark_front(&mut self, id: Option<u32>) {
        if let Some(node) = id.and_then(|id| self.nodes.iter_mut().find(|n| n.id == id)) {
            node.chapter_kind = ChapterKind::Front;
            node.narrate = false;
        }
    }

    /// 某个卷下是否已经有章。
    pub fn has_children(&self, volume: u32) -> bool {
        self.nodes.iter().any(|n| n.parent == Some(volume))
    }

    /// 去掉没有章的卷，计算统计，生成最终结果。
    pub fn finish(mut self, meta: BookMeta) -> ImportedBook {
        let empty: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Volume)
            .filter(|v| !self.nodes.iter().any(|c| c.parent == Some(v.id)))
            .map(|v| v.id)
            .collect();
        for id in &empty {
            if let Some(v) = self.nodes.iter().find(|n| n.id == *id) {
                let message = format!("卷“{}”下没有章，已忽略", v.title);
                self.warnings.push(ImportWarning { message });
            }
        }
        self.nodes.retain(|n| !empty.contains(&n.id));
        if self.nodes.is_empty() {
            self.warn("没有找到任何正文");
        }
        let preview = ImportPreview {
            source_path: meta.source_path,
            format: meta.format,
            title: meta.title,
            author: meta.author,
            language: meta.language,
            cover: meta.cover,
            has_volumes: false,
            nodes: self.nodes,
            warnings: self.warnings,
        };
        let preview = recompute(&preview, &self.paragraphs);
        ImportedBook {
            preview,
            paragraphs: Arc::new(self.paragraphs),
        }
    }
}
