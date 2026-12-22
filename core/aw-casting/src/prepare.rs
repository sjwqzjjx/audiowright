// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 正式选角与评测共用的批次预处理：只读后文、人工确认标记与锁定句剔除、非台词行的线索清理。
//! 两条路径发给模型的请求由同一套函数构造，评测才能反映正式提示词。

use crate::{Batch, Line, LineKind, RuleHint, SpeakerNote};
use aw_text::Lang;

/// 处理一批，返回只读后文。`chapter_lines` 是本章完整行表（未过滤，含锁定句）；
/// `chapter_hints` 与它等长，本批中变成旁白的行线索会被清掉。
/// `locked` 按句子 ID 给出锁定的说话人：`None` 未锁定，`Some(None)` 锁定但角色已不存在。
pub fn prepare_batch(
    batch: &mut Batch,
    chapter_lines: &[Line],
    boundaries: &[i64],
    lang: Lang,
    chapter_hints: &mut [Option<RuleHint>],
    locked: &dyn Fn(i64) -> Option<Option<String>>,
) -> String {
    let following = batch.following_prompt(chapter_lines, boundaries, lang);
    for line in batch.context.iter_mut().chain(&mut batch.lines) {
        mark_locked(line, locked);
    }
    for (i, line) in batch.lines.iter().enumerate() {
        if line.kind != LineKind::Dialogue
            && let Some(hint) = chapter_hints.get_mut(batch.start + i)
        {
            *hint = None;
        }
    }
    following
}

/// 已锁定的台词句不再交给模型判定：标出确认的说话人，剔除锁定句；整句都锁定时降为只读旁白。
fn mark_locked(line: &mut Line, locked: &dyn Fn(i64) -> Option<Option<String>>) {
    if line.kind != LineKind::Dialogue {
        return;
    }
    let mut names: Vec<String> = Vec::new();
    let mut kept = Vec::with_capacity(line.segment_ids.len());
    for &sid in &line.segment_ids {
        match locked(sid) {
            Some(name) => {
                let name = name.unwrap_or_else(|| "?".into());
                if names.last() != Some(&name) {
                    names.push(name);
                }
            }
            None => kept.push(sid),
        }
    }
    if names.is_empty() {
        return;
    }
    line.note = Some(SpeakerNote::Confirmed(names));
    line.segment_ids = kept;
    if line.segment_ids.is_empty() {
        line.kind = LineKind::Narration;
    }
}
