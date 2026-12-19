// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 属性测试：任意段落切分后，非停顿句拼回去等于原文（去掉空白和合法的停顿标记）。

use aw_text::{Lang, Piece, SegmentKind, parse_pauses, segment_paragraph};
use proptest::prelude::*;

fn strip_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn without_markers(s: &str) -> String {
    parse_pauses(s)
        .into_iter()
        .filter_map(|p| match p {
            Piece::Text(t) => Some(t),
            Piece::Pause { .. } => None,
        })
        .collect()
}

fn alphabet() -> impl Strategy<Value = String> {
    let atoms = prop::sample::select(vec![
        "你",
        "好",
        "说",
        "走",
        "。",
        "！",
        "？",
        "…",
        "——",
        "“",
        "”",
        "「",
        "」",
        "『",
        "』",
        "，",
        "；",
        "、",
        "：",
        "a",
        "B",
        "Mr.",
        " ",
        "\"",
        "'",
        ".",
        "!",
        "?",
        ",",
        "3.5",
        "[pause 300ms]",
        "[pause 99999ms]",
        "[",
        "]",
        "\n",
        "（",
        "）",
        "don't",
    ]);
    prop::collection::vec(atoms, 0..400).prop_map(|v| v.concat())
}

proptest! {
    #[test]
    fn roundtrip(text in alphabet(), en in any::<bool>()) {
        let lang = if en { Lang::En } else { Lang::Zh };
        let (segs, _) = segment_paragraph(&text, lang);
        let joined: String = segs
            .iter()
            .filter(|s| s.kind != SegmentKind::Pause)
            .map(|s| s.text.as_str())
            .collect();
        prop_assert_eq!(strip_ws(&joined), strip_ws(&without_markers(&text)));
        for s in &segs {
            prop_assert!(s.kind == SegmentKind::Pause || !s.text.trim().is_empty());
            if s.kind != SegmentKind::Pause {
                let ok = match lang {
                    Lang::Zh => s.text.chars().filter(|c| !c.is_whitespace()).count() <= aw_text::MAX_ZH_CHARS,
                    Lang::En => s.text.split_whitespace().count() <= aw_text::MAX_EN_WORDS,
                };
                prop_assert!(ok, "too long: {}", s.text);
            }
        }
    }
}

proptest! {
    /// 规范化对任意输入都不 panic，且结果非空当且仅当输入非空白。
    #[test]
    fn normalize_never_panics(text in "[0-9a-zA-Z.,:/%$£€¥#@&~\\-—年月日第个 　你好]{0,80}", en in any::<bool>()) {
        let lang = if en { Lang::En } else { Lang::Zh };
        let out = aw_text::normalize(&text, lang, &aw_text::Lexicon::empty());
        prop_assert_eq!(out.trim().is_empty(), text.trim().is_empty());
    }
}
