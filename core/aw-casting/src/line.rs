// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角的输入单位：一行旁白或一个台词单元（一对引号里的话，可能被分句切成几句）。

use aw_project::{SegmentInfo, SegmentKind};
use aw_text::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Narration,
    Dialogue,
}

/// 一行。`para` 是章内段落序号；`segment_ids` 是组成它的句子（评测夹具里为空）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub para: u32,
    pub text: String,
    pub segment_ids: Vec<i64>,
}

const OPENERS: &[char] = &['“', '「', '『', '‘', '"', '\''];
const CLOSERS: &[char] = &['”', '」', '』', '’', '"', '\''];

/// 一章的句子 → 行。跳过标题和停顿；同一段里相邻的旁白合成一行；
/// 同一段里相邻的台词句，前一句没以右引号结束、后一句不以左引号开头时合成一个单元
/// （Ruling：LLM 按单元判定，一对引号里的话只问一次）。
pub fn lines_from_segments(segs: &[SegmentInfo]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for s in segs {
        let kind = match s.kind {
            SegmentKind::Narration => LineKind::Narration,
            SegmentKind::Dialogue => LineKind::Dialogue,
            SegmentKind::Heading | SegmentKind::Pause => continue,
        };
        let text = s.text_raw.trim();
        if let Some(last) = out.last_mut()
            && continues(last, kind, s.para_idx, text)
        {
            if s.lang == Lang::En {
                last.text.push(' ');
            }
            last.text.push_str(text);
            last.segment_ids.push(s.id);
            continue;
        }
        out.push(Line {
            kind,
            para: s.para_idx,
            text: text.to_string(),
            segment_ids: vec![s.id],
        });
    }
    out
}

fn continues(last: &Line, kind: LineKind, para: u32, text: &str) -> bool {
    if last.kind != kind || last.para != para {
        return false;
    }
    match kind {
        LineKind::Narration => true,
        LineKind::Dialogue => {
            let closed = last
                .text
                .trim_end_matches(['。', '！', '？', '!', '?', '…', '.', ','])
                .ends_with(CLOSERS);
            !closed && !text.starts_with(OPENERS)
        }
    }
}
