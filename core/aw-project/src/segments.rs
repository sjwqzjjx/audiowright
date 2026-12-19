// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 由原文生成句子：章标题句、段落分句、朗读文本。建项目和改文字共用。

use aw_text::{Lang, Lexicon, detect_lang, normalize, segment_paragraph};

use crate::SegmentKind;

/// 待插入的一句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSegment {
    pub kind: SegmentKind,
    pub para_idx: u32,
    pub text_raw: String,
    pub text_spoken: String,
    pub lang: Lang,
    pub pause_ms: Option<u32>,
}

/// 朗读文本：停顿句为空，其他句规范化。
pub fn spoken_for(kind: SegmentKind, raw: &str, lang: Lang, lexicon: &Lexicon) -> String {
    match kind {
        SegmentKind::Pause => String::new(),
        _ => normalize(raw, lang, lexicon),
    }
}

/// 章标题句（para_idx = 0）。
pub fn heading(title: &str, book_lang: Lang, lexicon: &Lexicon) -> NewSegment {
    let lang = detect_lang(title, book_lang);
    NewSegment {
        kind: SegmentKind::Heading,
        para_idx: 0,
        text_raw: title.to_string(),
        text_spoken: spoken_for(SegmentKind::Heading, title, lang, lexicon),
        lang,
        pause_ms: None,
    }
}

/// 一个段落切成的句子，共享同一个 `para_idx`。语言按段落检测，太短时沿用书的语言。
pub fn paragraph(text: &str, para_idx: u32, book_lang: Lang, lexicon: &Lexicon) -> Vec<NewSegment> {
    let lang = detect_lang(text, book_lang);
    let (raw, _warnings) = segment_paragraph(text, lang);
    raw.into_iter()
        .map(|s| {
            let kind = match s.kind {
                aw_text::SegmentKind::Narration => SegmentKind::Narration,
                aw_text::SegmentKind::Dialogue => SegmentKind::Dialogue,
                aw_text::SegmentKind::Pause => SegmentKind::Pause,
            };
            NewSegment {
                kind,
                para_idx,
                text_spoken: spoken_for(kind, &s.text, lang, lexicon),
                text_raw: s.text,
                lang,
                pause_ms: s.pause_ms,
            }
        })
        .collect()
}
