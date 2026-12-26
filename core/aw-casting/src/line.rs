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
/// `note` 是选角时附加的说话人标记，不属于正文：提示词在转义后的正文外面渲染它，正文里的方括号无法伪造。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub para: u32,
    pub text: String,
    pub segment_ids: Vec<i64>,
    pub note: Option<SpeakerNote>,
}

/// 行前的说话人标记。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SpeakerNote {
    /// 用户锁定的说话人，按出现顺序去重；角色已不存在时记“?”。
    Confirmed(Vec<String>),
    /// 前一批有依据的推测，只作线索。
    Estimate(String),
}

impl SpeakerNote {
    /// 标记里的名字（多人用“ / ”连接）。
    pub fn names(&self) -> String {
        match self {
            Self::Confirmed(names) => names.join(" / "),
            Self::Estimate(name) => name.clone(),
        }
    }

    /// 唯一且有名字的人工确认说话人。
    pub fn confirmed_speaker(&self) -> Option<&str> {
        match self {
            Self::Confirmed(names) if names.len() == 1 && names[0] != "?" => Some(&names[0]),
            _ => None,
        }
    }

    /// 标签文字（不含名字和方括号）。
    pub fn label(&self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Confirmed(_), Lang::En) => "User-confirmed",
            (Self::Confirmed(_), _) => "人工确认",
            (Self::Estimate(_), Lang::En) => "previous estimate",
            (Self::Estimate(_), _) => "前批推测",
        }
    }
}

impl Line {
    pub fn is_confirmed(&self) -> bool {
        matches!(self.note, Some(SpeakerNote::Confirmed(_)))
    }

    /// 给界面和审核说明看的文字：标记 + 正文，不转义。不得用于提示词。
    pub fn display_text(&self, lang: Lang) -> String {
        match &self.note {
            Some(note) => format!("[{} {}] {}", note.label(lang), note.names(), self.text),
            None => self.text.clone(),
        }
    }
}

const OPENERS: &[char] = &['“', '「', '『', '‘', '"', '\''];
const CLOSERS: &[char] = &['”', '」', '』', '’', '"', '\''];

/// 一章的句子 → 行。跳过标题和停顿；同一段里相邻的旁白合成一行；
/// 同一段里相邻的台词句，前一句没以右引号结束、后一句不以左引号开头时合成一个单元
/// （Ruling：LLM 按单元判定，一对引号里的话只问一次）。
pub fn lines_from_segments(segs: &[SegmentInfo]) -> Vec<Line> {
    lines_from_segments_with_boundaries(segs, &[])
}

/// 先按人工场界切开同段文本，避免把场界所在的句子吞进前一行。
pub(crate) fn lines_from_segments_with_boundaries(
    segs: &[SegmentInfo],
    boundaries: &[i64],
) -> Vec<Line> {
    let boundaries: std::collections::HashSet<_> = boundaries.iter().copied().collect();
    let mut out: Vec<Line> = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        let kind = match s.kind {
            SegmentKind::Narration => LineKind::Narration,
            // 旧版导入时把旁白里加引号的词切成了台词
            SegmentKind::Dialogue if quoted_word(segs, i) => LineKind::Narration,
            SegmentKind::Dialogue => LineKind::Dialogue,
            SegmentKind::Heading | SegmentKind::Pause => continue,
        };
        let text = s.text_raw.trim();
        if let Some(last) = out.last_mut()
            && !boundaries.contains(&s.id)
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
            note: None,
        });
    }
    out
}

/// 夹在旁白里、只是加了引号的词。用户亲自指定过说话人的不算。
fn quoted_word(segs: &[SegmentInfo], i: usize) -> bool {
    let s = &segs[i];
    let near = |j: Option<usize>| {
        j.and_then(|j| segs.get(j))
            .filter(|n| n.para_idx == s.para_idx)
            .map_or("", |n| n.text_raw.as_str())
    };
    !s.speaker_locked && aw_text::is_mention(near(i.checked_sub(1)), &s.text_raw, near(Some(i + 1)))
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
