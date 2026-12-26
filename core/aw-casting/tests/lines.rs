// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 由项目句子分出台词单元。

use aw_casting::{LineKind, lines_from_segments};
use aw_project::{SegmentInfo, SegmentKind, SegmentStatus};
use aw_text::Lang;

fn seg(id: i64, para: u32, kind: SegmentKind, text: &str) -> SegmentInfo {
    SegmentInfo {
        id,
        chapter_id: 1,
        idx: id as u32,
        para_idx: para,
        kind,
        text_raw: text.into(),
        text_spoken: text.into(),
        spoken_override: false,
        lang: Lang::Zh,
        pause_ms: None,
        status: SegmentStatus::Pending,
        character_id: None,
        emotion: None,
        intensity: None,
        confidence: 1.0,
        speaker_locked: false,
        voice_override: None,
    }
}

#[test]
fn group_units() {
    use SegmentKind::*;
    let segs = [
        seg(1, 0, Heading, "第一章"),
        seg(2, 1, Narration, "林舟站起来。"),
        seg(3, 1, Narration, "他说："),
        seg(4, 1, Dialogue, "“走吧。"),
        seg(5, 1, Dialogue, "快走！”"),
        seg(6, 1, Dialogue, "“去哪？”"),
        seg(7, 2, Pause, "[pause 400ms]"),
        seg(8, 2, Dialogue, "“回家。”"),
    ];
    let lines = lines_from_segments(&segs);
    let kinds: Vec<_> = lines.iter().map(|l| l.kind).collect();
    assert_eq!(
        kinds,
        vec![
            LineKind::Narration,
            LineKind::Dialogue,
            LineKind::Dialogue,
            LineKind::Dialogue
        ]
    );
    assert_eq!(lines[0].text, "林舟站起来。他说：");
    assert_eq!(lines[0].segment_ids, vec![2, 3]);
    assert_eq!(lines[1].text, "“走吧。快走！”");
    assert_eq!(lines[1].segment_ids, vec![4, 5]);
    assert_eq!(lines[2].segment_ids, vec![6]);
    assert_eq!(lines[3].para, 2);
}

/// 旧项目里被切成台词的加引号的词按旁白处理；用户指定过说话人的保持台词。
#[test]
fn quoted_words_inside_narration_are_not_dialogue_unless_locked() {
    let dialogue = |speaker_locked| {
        let segs = [
            seg(1, 0, SegmentKind::Narration, "他在门上写了一个"),
            SegmentInfo {
                speaker_locked,
                ..seg(2, 0, SegmentKind::Dialogue, "“武”")
            },
            seg(3, 0, SegmentKind::Narration, "字，转身离开。"),
        ];
        let lines = lines_from_segments(&segs);
        lines
            .iter()
            .filter(|l| l.kind == LineKind::Dialogue)
            .count()
    };
    assert_eq!(dialogue(false), 0);
    assert_eq!(dialogue(true), 1);
}
