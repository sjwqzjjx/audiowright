// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 情绪指令常量表：neutral 不传、其余 9 种 × 3 档 × 中英文都有且互不相同、分档复用 intensity_tier。

use std::collections::HashSet;

use aw_project::{Emotion, intensity_tier};
use aw_render::{DEFAULT_INTENSITY, emotion_instruct};
use aw_text::Lang;

const TIER_SAMPLES: [f32; 3] = [0.2, 0.55, 0.9];

#[test]
fn neutral_has_no_instruct() {
    for lang in [Lang::Zh, Lang::En] {
        for i in [0.0, 0.3, 0.5, 0.8, 1.0] {
            assert_eq!(emotion_instruct(Emotion::Neutral, i, lang), None);
        }
    }
}

#[test]
fn every_other_emotion_tier_and_language_is_distinct() {
    let mut seen = HashSet::new();
    for &e in Emotion::ALL.iter().filter(|e| **e != Emotion::Neutral) {
        for lang in [Lang::Zh, Lang::En] {
            for i in TIER_SAMPLES {
                let text = emotion_instruct(e, i, lang).expect("应有指令");
                assert!(!text.trim().is_empty());
                assert!(
                    !text.contains(','),
                    "不能含英文逗号（工作进程用逗号拼 speaker, instruct）：{text}"
                );
                assert!(seen.insert(text), "重复的指令：{text}");
            }
        }
    }
    assert_eq!(seen.len(), 9 * 2 * 3);
}

#[test]
fn tiering_reuses_intensity_tier() {
    for &(a, b) in &[(0.0, 0.39), (0.4, 0.7), (0.71, 1.0), (0.45, 0.65)] {
        assert_eq!(intensity_tier(a), intensity_tier(b));
        assert_eq!(
            emotion_instruct(Emotion::Angry, a, Lang::Zh),
            emotion_instruct(Emotion::Angry, b, Lang::Zh),
            "同档 {a} / {b} 应得到同一指令"
        );
    }
    for &(a, b) in &[(0.39, 0.4), (0.7, 0.71)] {
        assert_ne!(intensity_tier(a), intensity_tier(b));
        assert_ne!(
            emotion_instruct(Emotion::Angry, a, Lang::En),
            emotion_instruct(Emotion::Angry, b, Lang::En)
        );
    }
}

#[test]
fn default_intensity_is_middle_tier_and_language_matches() {
    assert_eq!(intensity_tier(DEFAULT_INTENSITY), 1);
    let zh = emotion_instruct(Emotion::Sad, 0.9, Lang::Zh).unwrap();
    let en = emotion_instruct(Emotion::Sad, 0.9, Lang::En).unwrap();
    assert!(zh.contains("非常"), "{zh}");
    assert!(en.is_ascii() && en.to_lowercase().contains("very"), "{en}");
    let light = emotion_instruct(Emotion::Sad, 0.1, Lang::Zh).unwrap();
    assert!(light.contains("略带"), "{light}");
}
