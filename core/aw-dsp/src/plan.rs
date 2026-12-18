// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章计划：逐句读一次，定下裁剪范围、句增益、停顿和时间线。之后的两遍都照着计划走。

use std::ops::Range;

use crate::DspError;
use crate::loudness::{MIN_MEASURE_MS, measure_lufs, median_gain_db, segment_gain_db};
use crate::pause::{PauseRules, SegmentKind};
use crate::resample::resample_linear;
use crate::source::{SegmentAudio, SegmentSource, read_all};
use crate::trim::{ms_to_samples, trim_range};

/// 全是停顿、没有任何有声句时用的采样率（Qwen3-TTS 的输出采样率）。
pub const DEFAULT_SAMPLE_RATE: u32 = 24_000;
/// 空句（整句低于静音阈值）用这么长的静音代替。
pub const EMPTY_SEGMENT_MS: u32 = 200;
/// 未就绪报错时最多列出多少句。
const NOT_READY_LIST_LIMIT: usize = 10;

/// 章里的一句。`source` 为 `None` 表示还没渲染好（`Pause` 句不需要音频）。
#[derive(Debug, Clone)]
pub struct Segment<S> {
    pub id: i64,
    pub kind: SegmentKind,
    pub para_idx: u32,
    pub pause_ms: u32,
    pub source: Option<S>,
}

/// 一句在章内的起止（毫秒，向下取整）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEntry {
    pub segment_id: i64,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// 一个有声句怎么处理。`trim` 是重采样到章采样率之后的样本范围。
#[derive(Debug, Clone, PartialEq)]
pub struct AudioPlan {
    pub trim: Range<usize>,
    pub gain_db: f64,
    /// 整句低于静音阈值：输出 `EMPTY_SEGMENT_MS` 的静音。
    pub empty: bool,
    pub source_rate: u32,
    /// 计划时读到的样本数（重采样前）。
    pub source_len: usize,
    /// 计划时读到的样本指纹，见 [`SegmentAudio::fingerprint`]。
    pub source_fingerprint: u64,
}

/// 计划里的一个有声句：先插 `lead_silence` 个样本的停顿，再放 `audio_len` 个样本。
#[derive(Debug, Clone, PartialEq)]
pub struct PlanItem {
    pub segment_index: usize,
    pub lead_silence: u64,
    pub audio_len: u64,
    pub audio: AudioPlan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChapterPlan {
    pub sample_rate: u32,
    pub items: Vec<PlanItem>,
    pub tail_silence: u64,
    pub total_samples: u64,
    pub timeline: Vec<TimelineEntry>,
    pub warnings: Vec<String>,
}

/// 读出一句并重采样到章采样率。返回（重采样后的音频，重采样前的样本数）；
/// 音频里的 `sample_rate` 仍是源采样率。
pub(crate) fn load_segment<S: SegmentSource>(
    src: &S,
    chapter_rate: u32,
) -> Result<(SegmentAudio, usize), DspError> {
    let audio = read_all(src)?;
    let source_len = audio.samples.len();
    let samples = resample_linear(&audio.samples, audio.sample_rate, chapter_rate);
    Ok((SegmentAudio { samples, ..audio }, source_len))
}

fn check_ready<S>(segments: &[Segment<S>]) -> Result<(), DspError> {
    let missing: Vec<i64> = segments
        .iter()
        .filter(|s| s.kind != SegmentKind::Pause && s.source.is_none())
        .map(|s| s.id)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(DspError::NotReady {
        total: missing.len(),
        ids: missing.into_iter().take(NOT_READY_LIST_LIMIT).collect(),
    })
}

fn audible<S>(segments: &[Segment<S>]) -> impl Iterator<Item = (usize, &S)> {
    segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind != SegmentKind::Pause)
        .filter_map(|(i, s)| s.source.as_ref().map(|src| (i, src)))
}

/// 第一遍之前的分析：逐句读一次。返回每个有声句的 (下标, 计划, 是否测过响度)。
fn analyze<S: SegmentSource>(
    segments: &[Segment<S>],
    rate: u32,
    warnings: &mut Vec<String>,
) -> Result<Vec<(usize, AudioPlan, bool)>, DspError> {
    let min_measure = ms_to_samples(MIN_MEASURE_MS, rate);
    audible(segments)
        .map(|(i, src)| {
            let (loaded, source_len) =
                load_segment(src, rate).map_err(|e| e.in_segment(segments[i].id))?;
            let source_fingerprint = loaded.fingerprint;
            let (source_rate, samples) = (loaded.sample_rate, loaded.samples);
            if loaded.repaired > 0 {
                warnings.push(format!(
                    "第 {} 句有 {} 个异常样本（NaN、无穷大或超出范围），已修正",
                    segments[i].id, loaded.repaired
                ));
            }
            let Some(trim) = trim_range(&samples, rate) else {
                warnings.push(format!("第 {} 句没有声音，用静音代替", segments[i].id));
                let plan = AudioPlan {
                    trim: 0..0,
                    gain_db: 0.0,
                    empty: true,
                    source_rate,
                    source_len,
                    source_fingerprint,
                };
                return Ok((i, plan, false));
            };
            let measured = trim.len() >= min_measure;
            let gain_db = if measured {
                segment_gain_db(measure_lufs(&samples[trim.clone()], rate)?)
            } else {
                0.0
            };
            Ok((
                i,
                AudioPlan {
                    trim,
                    gain_db,
                    empty: false,
                    source_rate,
                    source_len,
                    source_fingerprint,
                },
                measured,
            ))
        })
        .collect()
}

/// 把停顿、有声句排成时间线。
struct Layout {
    rate: u32,
    cursor: u64,
    timeline: Vec<TimelineEntry>,
}

impl Layout {
    fn ms(&self, samples: u64) -> u64 {
        samples * 1000 / u64::from(self.rate)
    }

    fn place(&mut self, id: i64, len: u64) {
        let start_ms = self.ms(self.cursor);
        self.cursor += len;
        let end_ms = self.ms(self.cursor);
        self.timeline.push(TimelineEntry {
            segment_id: id,
            start_ms,
            end_ms,
        });
    }

    /// 放一个停顿：有 Pause 句时用它们各自的时长（并各占一条时间线），否则用默认值。
    fn gap(&mut self, pauses: &mut Vec<(i64, u32)>, default_ms: u32) -> u64 {
        let start = self.cursor;
        if pauses.is_empty() {
            self.cursor += ms_to_samples(default_ms, self.rate) as u64;
        }
        for (id, ms) in pauses.drain(..) {
            self.place(id, ms_to_samples(ms, self.rate) as u64);
        }
        self.cursor - start
    }
}

/// 做章计划：校验就绪、逐句分析、排停顿和时间线。
pub fn plan_chapter<S: SegmentSource>(
    segments: &[Segment<S>],
    rules: &PauseRules,
) -> Result<ChapterPlan, DspError> {
    check_ready(segments)?;
    let rate = match audible(segments).next() {
        Some((i, src)) => src
            .open()
            .map_err(|e| e.in_segment(segments[i].id))?
            .sample_rate(),
        None => DEFAULT_SAMPLE_RATE,
    };
    if rate == 0 {
        return Err(DspError::InvalidSampleRate(rate));
    }
    let mut warnings = Vec::new();
    let mut analyzed = analyze(segments, rate, &mut warnings)?;
    let measured: Vec<f64> = analyzed
        .iter()
        .filter(|a| a.2)
        .map(|a| a.1.gain_db)
        .collect();
    let median = median_gain_db(&measured);
    for (_, plan, was_measured) in &mut analyzed {
        if !*was_measured && !plan.empty {
            plan.gain_db = median;
        }
    }
    let mut analyzed = analyzed.into_iter().map(|(i, p, _)| (i, p)).peekable();

    let mut layout = Layout {
        rate,
        cursor: 0,
        timeline: Vec::new(),
    };
    let mut items = Vec::new();
    let mut pauses: Vec<(i64, u32)> = Vec::new();
    let mut prev: Option<(SegmentKind, u32)> = None;
    for (i, seg) in segments.iter().enumerate() {
        if seg.kind == SegmentKind::Pause {
            pauses.push((seg.id, seg.pause_ms));
            continue;
        }
        let (_, audio) = analyzed.next_if(|(j, _)| *j == i).expect("有声句都已分析");
        let here = (seg.kind, seg.para_idx);
        let default_ms = prev.map_or(rules.chapter_start_ms, |p| rules.between(p, here));
        let lead_silence = layout.gap(&mut pauses, default_ms);
        let audio_len = if audio.empty {
            ms_to_samples(EMPTY_SEGMENT_MS, rate) as u64
        } else {
            audio.trim.len() as u64
        };
        layout.place(seg.id, audio_len);
        items.push(PlanItem {
            segment_index: i,
            lead_silence,
            audio_len,
            audio,
        });
        prev = Some(here);
    }
    let end_ms = if items.is_empty() {
        0
    } else {
        rules.chapter_end_ms
    };
    let tail_silence = layout.gap(&mut pauses, end_ms);
    Ok(ChapterPlan {
        sample_rate: rate,
        items,
        tail_silence,
        total_samples: layout.cursor,
        timeline: layout.timeline,
        warnings,
    })
}
