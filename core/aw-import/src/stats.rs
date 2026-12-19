// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 重算每章字数、时长和卷的汇总。

use crate::classify::{char_count, est_duration_ms};
use crate::{ImportPreview, NodeKind};

/// 返回重算过字数、时长、`has_volumes` 的新预览。
pub fn recompute(preview: &ImportPreview, paragraphs: &[String]) -> ImportPreview {
    let lang = preview.language;
    let mut nodes = preview.nodes.clone();
    for node in nodes.iter_mut().filter(|n| n.kind == NodeKind::Chapter) {
        let start = (node.paragraphs.start as usize).min(paragraphs.len());
        let end = (node.paragraphs.end as usize).clamp(start, paragraphs.len());
        let (chars, ms) = paragraphs[start..end]
            .iter()
            .fold((0u64, 0u64), |(c, m), p| {
                (c + char_count(p), m + est_duration_ms(p, lang))
            });
        node.char_count = u32::try_from(chars).unwrap_or(u32::MAX);
        node.est_duration_ms = ms;
    }
    let totals: Vec<(u32, u32, u64)> = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .map(|v| {
            let children = nodes.iter().filter(|c| c.parent == Some(v.id));
            let (c, m) = children.fold((0u32, 0u64), |(c, m), n| {
                (c.saturating_add(n.char_count), m + n.est_duration_ms)
            });
            (v.id, c, m)
        })
        .collect();
    for (id, chars, ms) in totals {
        if let Some(v) = nodes.iter_mut().find(|n| n.id == id) {
            v.char_count = chars;
            v.est_duration_ms = ms;
        }
    }
    let has_volumes = nodes.iter().any(|n| n.kind == NodeKind::Volume);
    ImportPreview {
        nodes,
        has_volumes,
        ..preview.clone()
    }
}
