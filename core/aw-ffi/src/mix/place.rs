// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 把音轨锚点换算成工程帧。锚点句可能不进拼接（朗读稿清空、合成失败被跳过），
//! 这时按原文顺序找在场的邻近句：起点往后，终点往前，不越出音轨自己的范围。
use super::{Clip, frames};
use crate::assemble::Planned;
use aw_project::{AssemblySegment, MixAnchor};

struct Line {
    id: i64,
    idx: u32,
    start: u64,
    end: u64,
}

/// 计划里在场的句子，按原文顺序。
pub(super) struct Lines {
    lines: Vec<Line>,
    /// 从这一句起还没读到（未就绪前缀）；`None` 表示整章。
    horizon: Option<u32>,
    total: u64,
}

/// 事件终点。前缀里还看不到终点的事件不能当作已经结束，否则会在前缀末尾误做淡出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    At(u64),
    Open,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Spot {
    Placed {
        start: i64,
        end: End,
    },
    /// 锚点还没生成到。
    Future,
    /// 确实无处可放，附原因。
    Nowhere(&'static str),
}

const DELETED: &str = "所在的句子已删除，请重新定位";
const SILENT: &str = "范围内没有可朗读的句子";
const OUTSIDE: &str = "按当前偏移和时长落在本章音频之外";

impl Lines {
    pub(super) fn new(p: &Planned, used: &[AssemblySegment], horizon: Option<u32>) -> Self {
        debug_assert_eq!(p.plan.timeline.len(), used.len());
        let lines = p.plan.timeline.iter().zip(used).map(|(t, s)| Line {
            id: t.segment_id,
            idx: s.idx,
            start: t.start_frame,
            end: t.end_frame,
        });
        Self {
            lines: lines.collect(),
            horizon,
            total: p.plan.total_frames,
        }
    }

    fn pending(&self, idx: u32) -> bool {
        self.horizon.is_some_and(|h| idx >= h)
    }

    /// 锚点句不在场时的暂缺结论：前缀里可能是后面的句子还没生成。
    fn absent(&self, why: &'static str) -> Spot {
        match self.horizon {
            Some(_) => Spot::Future,
            None => Spot::Nowhere(why),
        }
    }

    /// 起始句的起点。它不在场时取其后最近的在场句（不晚于 `until`）。
    fn start(&self, a: MixAnchor, until: Option<u32>) -> Option<&Line> {
        self.lines.iter().find(|l| l.id == a.id).or_else(|| {
            let i = self.lines.partition_point(|l| l.idx <= a.idx);
            self.lines
                .get(i)
                .filter(|l| until.is_none_or(|u| l.idx <= u))
        })
    }

    pub(super) fn place(&self, clip: &Clip) -> Spot {
        let s = &clip.info.settings;
        let mode = s.range_mode.as_str();
        let Some(first) = clip.first else {
            return Spot::Nowhere(DELETED);
        };
        let target = match mode {
            "scene" => clip.scene_end,
            "range" => clip.last,
            _ => None,
        };
        let spans = matches!(mode, "scene" | "range");
        if spans && target.is_none() {
            return Spot::Nowhere(DELETED);
        }
        if self.pending(first.idx) {
            return Spot::Future;
        }
        let anchor = match self.start(first, target.map(|t| t.idx)) {
            Some(line) => line.start,
            // 单次音效常放在清空朗读稿的拟声句上：它在章末时，从最后一句结束处起。
            None if !spans && mode != "chapter" && self.horizon.is_none() => {
                match self.lines.last() {
                    Some(line) => line.end,
                    None => return Spot::Nowhere(SILENT),
                }
            }
            None => return self.absent(SILENT),
        };
        let start = anchor as i64 + i64::from(s.offset_ms) * 48;
        let end = match (mode, target) {
            (_, Some(t)) => match self.lines.iter().find(|l| l.id == t.id) {
                Some(line) => End::At(line.end),
                None if self.pending(t.idx) => End::Open,
                None => {
                    let i = self.lines.partition_point(|l| l.idx < t.idx);
                    match i.checked_sub(1).map(|i| &self.lines[i]) {
                        Some(line) if line.end > anchor => End::At(line.end),
                        _ => return Spot::Nowhere(SILENT),
                    }
                }
            },
            ("chapter", _) if self.horizon.is_some() => End::Open,
            ("chapter", _) => End::At(self.total),
            ("fixed", _) => End::At((start + frames(s.duration_ms) as i64).max(0) as u64),
            _ => End::At((start + s.frames).max(0) as u64),
        };
        match end {
            End::At(end) if end <= start.max(0) as u64 => Spot::Nowhere(OUTSIDE),
            _ => Spot::Placed { start, end },
        }
    }
}
