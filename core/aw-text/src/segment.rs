// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 段落切分入口：停顿标记 → 引号 → 分句 → 限长。

use crate::Lang;
use crate::markup::{PAUSE_MAX_MS, PAUSE_MIN_MS, Piece, parse_pauses};
use crate::quote::split_quotes;
use crate::sentence::{limit_length, split_sentences};

/// 句子类型。`Heading` 由项目层在章首加，不由段落切分产生。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SegmentKind {
    Narration,
    Dialogue,
    Pause,
}

/// 切分出的一句。`Pause` 的 `text` 是原标记文字，`pause_ms` 有值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSegment {
    pub kind: SegmentKind,
    pub text: String,
    pub pause_ms: Option<u32>,
}

/// 文本处理中的非致命问题，例如停顿时长被夹紧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextWarning {
    pub message: String,
}

/// 把一个段落切成可以直接交给 TTS 的句子（先引号后分句，见计划 R2）。
pub fn segment_paragraph(text: &str, lang: Lang) -> (Vec<RawSegment>, Vec<TextWarning>) {
    let mut segs = Vec::new();
    let mut warnings = Vec::new();
    for piece in parse_pauses(text) {
        match piece {
            Piece::Text(t) => push_text(&mut segs, &t, lang),
            Piece::Pause { ms, clamped } => {
                if clamped {
                    warnings.push(TextWarning {
                        message: format!(
                            "停顿时长超出 {PAUSE_MIN_MS}–{PAUSE_MAX_MS} ms，已调整为 {ms} ms"
                        ),
                    });
                }
                segs.push(RawSegment {
                    kind: SegmentKind::Pause,
                    text: format!("[pause {ms}ms]"),
                    pause_ms: Some(ms),
                });
            }
        }
    }
    (segs, warnings)
}

fn push_text(segs: &mut Vec<RawSegment>, text: &str, lang: Lang) {
    for (kind, span) in split_quotes(text) {
        for sentence in split_sentences(&span, lang) {
            for part in limit_length(&sentence, lang) {
                segs.push(RawSegment {
                    kind,
                    text: part,
                    pause_ms: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(segs: &[RawSegment]) -> Vec<SegmentKind> {
        segs.iter().map(|s| s.kind).collect()
    }

    #[test]
    fn quote_cross_sentence() {
        let (segs, _) = segment_paragraph("“走吧。快走！”他说。", Lang::Zh);
        assert_eq!(
            kinds(&segs),
            vec![
                SegmentKind::Dialogue,
                SegmentKind::Dialogue,
                SegmentKind::Narration
            ]
        );
        assert_eq!(segs[0].text, "“走吧。");
        assert_eq!(segs[1].text, "快走！”");
    }

    #[test]
    fn pause_marker() {
        let (segs, warns) = segment_paragraph("甲。[pause 400ms]乙。", Lang::Zh);
        assert_eq!(
            kinds(&segs),
            vec![
                SegmentKind::Narration,
                SegmentKind::Pause,
                SegmentKind::Narration
            ]
        );
        assert_eq!(segs[1].pause_ms, Some(400));
        assert!(warns.is_empty());
    }

    #[test]
    fn pause_clamped() {
        let (segs, warns) = segment_paragraph("[pause 20000ms]", Lang::Zh);
        assert_eq!(segs[0].pause_ms, Some(10_000));
        assert_eq!(warns.len(), 1);
    }

    #[test]
    fn long_dialogue_limited() {
        let body = "很长的对话内容，".repeat(30);
        let (segs, _) = segment_paragraph(&format!("“{body}”"), Lang::Zh);
        assert!(segs.len() >= 2);
        assert!(segs.iter().all(|s| s.kind == SegmentKind::Dialogue));
        assert!(
            segs.iter()
                .all(|s| s.text.chars().count() <= crate::MAX_ZH_CHARS)
        );
    }
}
