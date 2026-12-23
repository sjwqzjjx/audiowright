// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章计划：逐句读一次，定下裁剪范围、句增益、停顿和时间线。之后的两遍都照着计划走。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::DspError;
use crate::loudness::{MIN_MEASURE_MS, measure_lufs, median_gain_db, segment_gain_db};
use crate::pause::{PauseRules, SegmentKind};
use crate::sinc_resample::{SincResampler, resampled_len};
use crate::source::{SegmentAudio, SegmentSource, read_all};
use crate::trim::{ms_to_samples, trim_range};

/// 全是停顿、没有任何有声句时用的采样率（Qwen3-TTS 的输出采样率）。
pub const DEFAULT_SAMPLE_RATE: u32 = 24_000;
/// 工程帧时钟。全章都是 24 kHz 人声时，处理一帧恰好对应两帧工程时间。
pub const PROJECT_RATE: u32 = 48_000;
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

/// 章内工程帧区间，左闭右开。毫秒仅供显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEntry {
    pub segment_id: i64,
    pub start_frame: u64,
    pub end_frame: u64,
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
    /// 裁剪后每 10 ms 的功率（未乘句增益），编码见 [`power_db`]。配乐闪避据此判断有无人声，
    /// 不必再解码一遍；与处理采样率无关，前缀增长时旧句子的值不变。
    pub power: Arc<[u8]>,
}

/// 功率编码的下限与步长（dB）。闪避只看 -54～-36 dB，加上 ±12 dB 句增益仍在范围内。
const POWER_FLOOR_DB: f32 = -70.0;
const POWER_STEP_DB: f32 = 0.25;

/// 还原 [`AudioPlan::power`] 的一格，单位 dBFS。
pub fn power_db(level: u8) -> f32 {
    POWER_FLOOR_DB + POWER_STEP_DB * f32::from(level)
}

fn power_levels(samples: &[f32], rate: u32) -> Arc<[u8]> {
    samples
        .chunks((rate as usize / 100).max(1))
        .map(|hop| {
            let power = hop.iter().map(|x| x * x).sum::<f32>() / hop.len() as f32;
            let db = 10.0 * power.max(1e-10).log10();
            // `as` 对浮点数是饱和转换
            ((db - POWER_FLOOR_DB) / POWER_STEP_DB).round() as u8
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLayout {
    Mono,
    Stereo,
}

/// 一条人声素材的项目引用。缓存键与实际读取路径分离，导出时路径可以指向快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRef {
    pub character_id: Option<i64>,
    pub text_uid: String,
    pub para_uid: String,
    pub text_version: i64,
    pub rev: i64,
    pub cache_key: String,
    pub layout: ChannelLayout,
}

/// 先插入前导停顿，再按 audio 的裁剪范围和增益播放素材。长度以处理采样率计。
#[derive(Debug, Clone, PartialEq)]
pub struct PlanItem {
    pub track: Option<TrackRef>,
    pub segment_index: usize,
    pub lead_silence: u64,
    pub audio_len: u64,
    pub audio: AudioPlan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChapterPlan {
    /// 实际处理采样率，工程时间线始终使用 PROJECT_RATE。
    pub sample_rate: u32,
    pub total_frames: u64,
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
    if audio.sample_rate == chapter_rate || source_len == 0 {
        return Ok((audio, source_len));
    }
    let target = resampled_len(source_len as u64, audio.sample_rate, chapter_rate) as usize;
    let mut converter = SincResampler::new(audio.sample_rate, chapter_rate)?;
    let mut samples = converter.process(&audio.samples)?;
    while samples.len() < target {
        samples.extend(converter.flush()?);
    }
    samples.truncate(target);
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

/// 句子分析函数：(句子, 来源, 章采样率) → 分析结果。
pub type Analyzer<'a, S> =
    dyn FnMut(&Segment<S>, &S, u32) -> Result<SegmentAnalysis, DspError> + 'a;

/// 一句的分析结果：只取决于这一句的音频和章采样率，可以按缓存文件缓存起来复用。
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentAnalysis {
    /// `gain_db` 在 `measured` 为 false 时是 0（做计划时换成同章中位数）。
    pub plan: AudioPlan,
    /// 句子够长、测过句响度。
    pub measured: bool,
    /// 被修正的异常样本数（NaN、无穷大或超出范围）。
    pub repaired: usize,
}

impl SegmentAnalysis {
    /// 原生 24 kHz 的分析换到 48 kHz 工程时钟：裁剪点恰好翻倍，句增益沿用原值，
    /// 所以加配乐前后每句人声的裁剪和增益完全一样，也不必重采样后再分析一遍。
    #[must_use]
    pub fn doubled(mut self) -> Self {
        self.plan.trim = self.plan.trim.start * 2..self.plan.trim.end * 2;
        self
    }
}

/// 读一句、裁剪、测句响度。错误带上句子 id。
pub fn analyze_segment<S: SegmentSource>(
    segment_id: i64,
    src: &S,
    rate: u32,
) -> Result<SegmentAnalysis, DspError> {
    let (loaded, source_len) = load_segment(src, rate).map_err(|e| e.in_segment(segment_id))?;
    let source_fingerprint = loaded.fingerprint;
    let (source_rate, samples, repaired) = (loaded.sample_rate, loaded.samples, loaded.repaired);
    let Some(trim) = trim_range(&samples, rate) else {
        let plan = AudioPlan {
            trim: 0..0,
            gain_db: 0.0,
            empty: true,
            source_rate,
            source_len,
            source_fingerprint,
            power: Arc::default(),
        };
        return Ok(SegmentAnalysis {
            plan,
            measured: false,
            repaired,
        });
    };
    let measured = trim.len() >= ms_to_samples(MIN_MEASURE_MS, rate);
    let gain_db = if measured {
        segment_gain_db(measure_lufs(&samples[trim.clone()], rate)?)
    } else {
        0.0
    };
    Ok(SegmentAnalysis {
        plan: AudioPlan {
            power: power_levels(&samples[trim.clone()], rate),
            trim,
            gain_db,
            empty: false,
            source_rate,
            source_len,
            source_fingerprint,
        },
        measured,
        repaired,
    })
}

/// 全章均为原生 24 kHz 人声时保留轻量路径，其他来源和混合素材使用工程时钟。
pub fn chapter_rate<S: SegmentSource>(segments: &[Segment<S>]) -> Result<u32, DspError> {
    for (i, src) in audible(segments) {
        let rate = src
            .open()
            .map_err(|e| e.in_segment(segments[i].id))?
            .sample_rate();
        if rate == 0 {
            return Err(DspError::InvalidSampleRate(rate).in_segment(segments[i].id));
        }
        if rate != DEFAULT_SAMPLE_RATE {
            return Ok(PROJECT_RATE);
        }
    }
    Ok(DEFAULT_SAMPLE_RATE)
}

/// 逐句分析（用调用方给的分析函数，可以带缓存），并生成警告。
/// 返回每个有声句的 (下标, 计划, 是否测过响度)。
fn analyze<S>(
    segments: &[Segment<S>],
    rate: u32,
    analyzer: &mut Analyzer<'_, S>,
    warnings: &mut Vec<String>,
) -> Result<Vec<(usize, AudioPlan, bool)>, DspError> {
    audible(segments)
        .map(|(i, src)| {
            let a = analyzer(&segments[i], src, rate)?;
            if a.repaired > 0 {
                warnings.push(format!(
                    "第 {} 句有 {} 个异常样本（NaN、无穷大或超出范围），已修正",
                    segments[i].id, a.repaired
                ));
            }
            if a.plan.empty {
                warnings.push(format!("第 {} 句没有声音，用静音代替", segments[i].id));
            }
            Ok((i, a.plan, a.measured))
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
        let start_frame = resampled_len(self.cursor, self.rate, PROJECT_RATE);
        let start_ms = self.ms(self.cursor);
        self.cursor += len;
        let end_ms = self.ms(self.cursor);
        self.timeline.push(TimelineEntry {
            segment_id: id,
            start_frame,
            end_frame: resampled_len(self.cursor, self.rate, PROJECT_RATE),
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
    plan_chapter_with(segments, rules, &mut |seg, src, rate| {
        analyze_segment(seg.id, src, rate)
    })
}

/// 同 [`plan_chapter`]，每句的分析交给 `analyzer`，调用方可按素材和处理采样率缓存。
pub fn plan_chapter_with<S: SegmentSource>(
    segments: &[Segment<S>],
    rules: &PauseRules,
    analyzer: &mut Analyzer<'_, S>,
) -> Result<ChapterPlan, DspError> {
    check_ready(segments)?;
    build_plan(segments, rules, chapter_rate(segments)?, analyzer)
}

/// 增量拼接可以从已有分析中确定处理采样率，避免每次追加都重新打开整个前缀。
pub fn plan_chapter_at_rate_with<S: SegmentSource>(
    segments: &[Segment<S>],
    rules: &PauseRules,
    rate: u32,
    analyzer: &mut Analyzer<'_, S>,
) -> Result<ChapterPlan, DspError> {
    if !matches!(rate, DEFAULT_SAMPLE_RATE | PROJECT_RATE) {
        return Err(DspError::InvalidSampleRate(rate));
    }
    check_ready(segments)?;
    build_plan(segments, rules, rate, analyzer)
}

fn build_plan<S>(
    segments: &[Segment<S>],
    rules: &PauseRules,
    rate: u32,
    analyzer: &mut Analyzer<'_, S>,
) -> Result<ChapterPlan, DspError> {
    let mut warnings = Vec::new();
    let mut analyzed = analyze(segments, rate, analyzer, &mut warnings)?;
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
    let mut source_totals = HashMap::<u32, u64>::new();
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
            // 44.1 kHz 等非整倍数素材，保留到文件末尾时按累计源帧取整。
            // 若尾部已裁掉，裁剪点本身就在处理帧网格上，不再补偿。
            let from = audio.source_rate;
            let n = audio.source_len as u64;
            let mut len = audio.trim.len() as u64;
            if !rate.is_multiple_of(from) && audio.trim.end as u64 == resampled_len(n, from, rate) {
                let prior = source_totals.entry(from).or_default();
                let frames =
                    resampled_len(*prior + n, from, rate) - resampled_len(*prior, from, rate);
                *prior += n;
                len = frames.saturating_sub(audio.trim.start as u64);
            }
            len
        };
        layout.place(seg.id, audio_len);
        items.push(PlanItem {
            track: None,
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
        total_frames: resampled_len(layout.cursor, rate, PROJECT_RATE),
        items,
        tail_silence,
        total_samples: layout.cursor,
        timeline: layout.timeline,
        warnings,
    })
}
