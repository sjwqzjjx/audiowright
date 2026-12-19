// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 停顿规则（毫秒）。常量集中在这里，以后进设置。

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SegmentKind {
    Narration,
    Dialogue,
    Heading,
    /// 纯停顿：没有音频，用自己的 `pause_ms` 替代该位置的默认停顿。
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseRules {
    pub chapter_start_ms: u32,
    pub chapter_end_ms: u32,
    pub after_heading_ms: u32,
    pub paragraph_ms: u32,
    /// 同段内对话 ↔ 旁白切换
    pub speaker_switch_ms: u32,
    /// 同段内同一类连续
    pub same_speaker_ms: u32,
}

impl Default for PauseRules {
    fn default() -> Self {
        Self {
            chapter_start_ms: 1500,
            chapter_end_ms: 1500,
            after_heading_ms: 1000,
            paragraph_ms: 600,
            speaker_switch_ms: 250,
            same_speaker_ms: 120,
        }
    }
}

impl PauseRules {
    /// 两个有声句之间的默认停顿。参数是 (类型, 段落号)。
    /// 优先级：标题之后 > 段落边界 > 对话旁白切换 > 其余。
    pub fn between(&self, prev: (SegmentKind, u32), next: (SegmentKind, u32)) -> u32 {
        let (prev_kind, prev_para) = prev;
        let (next_kind, next_para) = next;
        if prev_kind == SegmentKind::Heading {
            self.after_heading_ms
        } else if prev_para != next_para {
            self.paragraph_ms
        } else if prev_kind != next_kind {
            self.speaker_switch_ms
        } else {
            self.same_speaker_ms
        }
    }
}
