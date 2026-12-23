// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 计划变了以后，把章内帧位置按“句子 + 句内偏移”换算到新计划。
//!
//! 每个有声句占一段 `[前导停顿起点, 音频终点)`。位置落在某句这一段里时记“这句 + 段内偏移”；
//! 落在最后一句之后（前缀末尾的停顿句、从未就绪处打开）时记“这句音频终点之后多少帧”。
//! 前面的句子换了一版、长度变了，续播位置跟着那一句走，不会跳字或重复。

use crate::assemble::Planned;

/// 把毫秒或另一采样率的帧位置换到当前计划。完整章节不能越过章末，
/// 未就绪前缀保留目标，让之后补齐的音频仍可从指定位置起播。
pub(crate) fn position(planned: &Planned, value: u64, scale: u32) -> u64 {
    let frames = u128::from(value) * u128::from(planned.sample_rate()) / u128::from(scale);
    let limit = if planned.complete {
        planned.limit
    } else {
        u64::MAX
    };
    frames.min(u128::from(limit)) as u64
}

/// 位置相对某一句的描述。
enum Anchor {
    /// 在这句的段内（前导停顿或音频里），偏移从段起点算。
    Within { id: i64, offset: u64 },
    /// 在这句音频结束之后。
    After { id: i64, past: u64 },
}

/// 每个有声句：（句子 id，段起点，音频终点）。
fn spans(planned: &Planned) -> impl Iterator<Item = (i64, u64, u64)> + '_ {
    let mut cursor = 0u64;
    planned.plan.items.iter().map(move |item| {
        let start = cursor;
        cursor += item.lead_silence + item.audio_len;
        (planned.segments[item.segment_index].id, start, cursor)
    })
}

fn anchor(planned: &Planned, pos: u64) -> Option<Anchor> {
    let (id, start, end) = spans(planned)
        .take_while(|&(_, start, _)| start <= pos)
        .last()?;
    Some(if pos < end {
        Anchor::Within {
            id,
            offset: pos - start,
        }
    } else {
        Anchor::After {
            id,
            past: pos - end,
        }
    })
}

/// `pos` 在 `old` 里对应的句子，在 `new` 里的位置。那一句不在新计划里时位置不变。
pub(crate) fn remap(old: &Planned, new: &Planned, pos: u64) -> u64 {
    let convert = |n| position(new, n, old.sample_rate());
    let Some(a) = anchor(old, pos) else {
        return convert(pos);
    };
    let id = match a {
        Anchor::Within { id, .. } | Anchor::After { id, .. } => id,
    };
    let Some((_, start, end)) = spans(new).find(|&(sid, _, _)| sid == id) else {
        return convert(pos);
    };
    match a {
        Anchor::Within { offset, .. } => start + convert(offset).min(end - start),
        Anchor::After { past, .. } => end.saturating_add(convert(past)),
    }
}
