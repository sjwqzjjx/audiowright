// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 情绪指令（设计 §4）：emotion × 强度档位 × 语言 → Qwen3-TTS CustomVoice 的 `instruct`。
//! 档位一律经 [`aw_project::intensity_tier`] 计算（与“改情绪置过时”的判断同一个函数），
//! 同档内的强度微调得到同一条指令、同一个缓存键，不触发重做。neutral 不传指令。
//! 指令里不用英文逗号：工作进程按 mlx-audio-swift 的约定拼成 `"音色, 指令"`。

use aw_project::{Emotion, intensity_tier};
use aw_text::Lang;

/// 台词没有强度时按默认档处理。
pub const DEFAULT_INTENSITY: f32 = 0.5;

/// 每种情绪三档（略带 / 默认 / 非常）的中文、英文指令。下标 = `intensity_tier`。
struct Row {
    zh: [&'static str; 3],
    en: [&'static str; 3],
}

const fn row(zh: [&'static str; 3], en: [&'static str; 3]) -> Row {
    Row { zh, en }
}

fn table(emotion: Emotion) -> Option<&'static Row> {
    static HAPPY: Row = row(
        [
            "用略带开心的语气说",
            "用开心的语气说",
            "用非常开心、兴高采烈的语气说",
        ],
        [
            "Speak in a slightly happy tone.",
            "Speak in a happy tone.",
            "Speak in a very happy and joyful tone.",
        ],
    );
    static SAD: Row = row(
        [
            "用略带难过的语气说",
            "用难过的语气说",
            "用非常难过、几乎要哭出来的语气说",
        ],
        [
            "Speak in a slightly sad tone.",
            "Speak in a sad tone.",
            "Speak in a very sad tone as if close to tears.",
        ],
    );
    static ANGRY: Row = row(
        [
            "用略带生气的语气说",
            "用生气的语气说",
            "用非常生气、怒气冲冲的语气说",
        ],
        [
            "Speak in a slightly annoyed tone.",
            "Speak in an angry tone.",
            "Speak in a very angry and furious tone.",
        ],
    );
    static FEARFUL: Row = row(
        [
            "用略带害怕的语气说",
            "用害怕的语气说",
            "用非常害怕、声音发抖的语气说",
        ],
        [
            "Speak in a slightly nervous tone.",
            "Speak in a fearful tone.",
            "Speak in a very frightened and trembling voice.",
        ],
    );
    static SURPRISED: Row = row(
        [
            "用略带惊讶的语气说",
            "用惊讶的语气说",
            "用非常惊讶、难以置信的语气说",
        ],
        [
            "Speak in a slightly surprised tone.",
            "Speak in a surprised tone.",
            "Speak in a very surprised and astonished tone.",
        ],
    );
    static DISGUSTED: Row = row(
        [
            "用略带厌恶的语气说",
            "用厌恶的语气说",
            "用非常厌恶、嫌弃至极的语气说",
        ],
        [
            "Speak in a slightly displeased tone.",
            "Speak in a disgusted tone.",
            "Speak in a very disgusted and contemptuous tone.",
        ],
    );
    static TENDER: Row = row(
        [
            "用略带温柔的语气说",
            "用温柔的语气说",
            "用非常温柔、轻声细语的语气说",
        ],
        [
            "Speak in a slightly gentle tone.",
            "Speak in a tender and gentle tone.",
            "Speak in a very tender and soft voice.",
        ],
    );
    static SERIOUS: Row = row(
        [
            "用略带严肃的语气说",
            "用严肃的语气说",
            "用非常严肃、郑重其事的语气说",
        ],
        [
            "Speak in a slightly serious tone.",
            "Speak in a serious tone.",
            "Speak in a very serious and solemn tone.",
        ],
    );
    static EXCITED: Row = row(
        [
            "用略带激动的语气说",
            "用激动的语气说",
            "用非常激动、情绪高涨的语气说",
        ],
        [
            "Speak in a slightly excited tone.",
            "Speak in an excited tone.",
            "Speak in a very excited and thrilled tone.",
        ],
    );
    Some(match emotion {
        Emotion::Neutral => return None,
        Emotion::Happy => &HAPPY,
        Emotion::Sad => &SAD,
        Emotion::Angry => &ANGRY,
        Emotion::Fearful => &FEARFUL,
        Emotion::Surprised => &SURPRISED,
        Emotion::Disgusted => &DISGUSTED,
        Emotion::Tender => &TENDER,
        Emotion::Serious => &SERIOUS,
        Emotion::Excited => &EXCITED,
    })
}

/// emotion + intensity（按 `intensity_tier` 分档）+ 语言 → 指令；neutral 返回 None。
pub fn emotion_instruct(emotion: Emotion, intensity: f32, lang: Lang) -> Option<&'static str> {
    let r = table(emotion)?;
    let tier = usize::from(intensity_tier(intensity).min(2));
    Some(match lang {
        Lang::Zh => r.zh[tier],
        Lang::En => r.en[tier],
    })
}
