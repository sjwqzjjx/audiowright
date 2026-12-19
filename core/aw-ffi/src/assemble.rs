// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 一章的拼接输入：从项目读句子、判断就绪、做章计划（播放和导出共用）。
//!
//! 全部就绪时用整章计划；否则只取第一句未就绪的有声句之前的前缀，输出到前缀最后一句结束
//! （前缀末尾是停顿句时含这些停顿），不输出前缀计划的章尾停顿。计划和整章响度按章缓存在
//! 进程内的 LRU（16 章）里，句子的缓存路径、类型、段落、停顿有任何变化就失效。

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use aw_dsp::{
    ChapterPlan, DspError, PauseRules, Segment, SegmentAnalysis, SegmentKind as DspKind, WavSource,
    analyze_segment, measure_chapter_cancellable, plan_chapter_with,
};
use aw_project::{AssemblySegment, SegmentKind, SegmentStatus};

use crate::audio_errors::AudioError;
use crate::project::Project;

/// LRU 里最多缓存的章数。
const PLAN_CACHE_CHAPTERS: usize = 16;
/// 句级分析缓存最多条数（每条约 100 字节，20 万条约 20 MB），满了按先进先出淘汰。
const ANALYSIS_CACHE_ENTRIES: usize = 200_000;

/// 从项目读出的一章：已去掉就绪的空白句。
pub(crate) struct ChapterInput {
    pub chapter_id: i64,
    pub segments: Vec<AssemblySegment>,
    /// 第一句没有可用音频的有声句（未渲染、失败、缓存文件丢失）。
    pub first_unready: Option<usize>,
}

pub(crate) fn needs_audio(s: &AssemblySegment) -> bool {
    s.kind != SegmentKind::Pause
}

/// 就绪的空白句不进拼接（渲染器不给它写缓存）。
pub(crate) fn kept(s: &AssemblySegment) -> bool {
    !(needs_audio(s) && s.blank && s.status == SegmentStatus::Ready)
}

/// 留下的句子里没有可用音频的有声句（未渲染、失败、缓存文件丢失）。
pub(crate) fn unready(s: &AssemblySegment) -> bool {
    needs_audio(s) && s.audio_path.is_none()
}

/// 读一章的拼接输入。
pub(crate) fn load_chapter(
    project: &aw_project::Project,
    chapter_id: i64,
) -> Result<ChapterInput, AudioError> {
    if !project.chapters()?.iter().any(|c| c.id == chapter_id) {
        return Err(AudioError::Invalid {
            message: format!("章不存在：{chapter_id}"),
        });
    }
    let segments: Vec<AssemblySegment> = project
        .assembly_segments(chapter_id)?
        .into_iter()
        .filter(kept)
        .collect();
    let first_unready = segments.iter().position(unready);
    Ok(ChapterInput {
        chapter_id,
        segments,
        first_unready,
    })
}

/// 先在 FFI 项目锁里读输入，放锁以后再做计划（计划要读音频文件）。
pub(crate) fn load_from(
    project: &Project,
    chapter_id: i64,
) -> Result<(PathBuf, ChapterInput), AudioError> {
    let guard = project.lock()?;
    let input = load_chapter(&guard, chapter_id)?;
    Ok((guard.path().to_path_buf(), input))
}

/// 一句里影响拼接结果的全部输入。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    id: i64,
    kind: SegmentKind,
    para_idx: u32,
    pause_ms: Option<u32>,
    audio_path: Option<PathBuf>,
}

fn signature(segments: &[AssemblySegment]) -> Vec<Signature> {
    segments
        .iter()
        .map(|s| Signature {
            id: s.id,
            kind: s.kind,
            para_idx: s.para_idx,
            pause_ms: s.pause_ms,
            audio_path: s.audio_path.clone(),
        })
        .collect()
}

fn dsp_kind(k: SegmentKind) -> DspKind {
    match k {
        SegmentKind::Narration => DspKind::Narration,
        SegmentKind::Dialogue => DspKind::Dialogue,
        SegmentKind::Heading => DspKind::Heading,
        SegmentKind::Pause => DspKind::Pause,
    }
}

fn dsp_segment(s: &AssemblySegment) -> Segment<WavSource> {
    Segment {
        id: s.id,
        kind: dsp_kind(s.kind),
        para_idx: s.para_idx,
        pause_ms: s.pause_ms.unwrap_or(0),
        source: s.audio_path.clone().map(WavSource::new),
    }
}

/// 做好的章计划。
pub(crate) struct Planned {
    pub plan: Arc<ChapterPlan>,
    pub segments: Arc<[Segment<WavSource>]>,
    /// 整章都就绪。
    pub complete: bool,
    /// 可以输出的样本数：整章时等于总长；前缀时到前缀最后一句结束。
    pub limit: u64,
    measured: OnceLock<f64>,
}

impl Planned {
    fn new(plan: ChapterPlan, segments: Vec<Segment<WavSource>>, complete: bool) -> Self {
        let ends_with_pause = segments.last().is_none_or(|s| s.kind == DspKind::Pause);
        let limit = if complete || ends_with_pause {
            plan.total_samples
        } else {
            plan.total_samples - plan.tail_silence
        };
        Self {
            plan: Arc::new(plan),
            segments: segments.into(),
            complete,
            limit,
            measured: OnceLock::new(),
        }
    }

    /// 积分响度（第一遍），算过就直接用。前缀计划时是“已就绪部分”的估计值。
    pub fn measured(&self, stop: &dyn Fn() -> bool) -> Result<f64, DspError> {
        if let Some(&v) = self.measured.get() {
            return Ok(v);
        }
        let v = measure_chapter_cancellable(&self.plan, &self.segments, stop)?;
        Ok(*self.measured.get_or_init(|| v))
    }

    pub fn sample_rate(&self) -> u32 {
        self.plan.sample_rate
    }

    pub fn samples_to_ms(&self, samples: u64) -> u64 {
        samples * 1000 / u64::from(self.plan.sample_rate)
    }
}

struct CacheEntry {
    project: PathBuf,
    chapter_id: i64,
    signature: Vec<Signature>,
    planned: Arc<Planned>,
}

fn cache() -> &'static Mutex<VecDeque<CacheEntry>> {
    static CACHE: OnceLock<Mutex<VecDeque<CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn cached(project: &Path, chapter_id: i64, sig: &[Signature]) -> Option<Arc<Planned>> {
    let mut lru = cache().lock().ok()?;
    let pos = lru
        .iter()
        .position(|e| e.chapter_id == chapter_id && e.project == project)?;
    let entry = lru.remove(pos)?;
    let hit = (entry.signature == sig).then(|| entry.planned.clone());
    if hit.is_some() {
        lru.push_front(entry);
    }
    hit
}

fn remember(project: &Path, chapter_id: i64, signature: Vec<Signature>, planned: Arc<Planned>) {
    let Ok(mut lru) = cache().lock() else { return };
    lru.retain(|e| !(e.chapter_id == chapter_id && e.project == project));
    lru.push_front(CacheEntry {
        project: project.to_path_buf(),
        chapter_id,
        signature,
        planned,
    });
    lru.truncate(PLAN_CACHE_CHAPTERS);
}

/// 句级分析缓存的键：缓存文件路径的哈希和章采样率。
type AnalysisKey = (u64, u32);

#[derive(Default)]
struct AnalysisCache {
    entries: HashMap<AnalysisKey, SegmentAnalysis>,
    order: VecDeque<AnalysisKey>,
}

fn analysis_cache() -> &'static Mutex<AnalysisCache> {
    static CACHE: OnceLock<Mutex<AnalysisCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(AnalysisCache::default()))
}

fn analysis_key(src: &WavSource, rate: u32) -> AnalysisKey {
    let mut h = DefaultHasher::new();
    src.path.hash(&mut h);
    (h.finish(), rate)
}

/// 分析一句，命中缓存就不读文件。
pub(crate) fn cached_analysis(
    seg: &Segment<WavSource>,
    src: &WavSource,
    rate: u32,
) -> Result<SegmentAnalysis, DspError> {
    let key = analysis_key(src, rate);
    if let Some(hit) = analysis_cache()
        .lock()
        .ok()
        .and_then(|c| c.entries.get(&key).cloned())
    {
        return Ok(hit);
    }
    let analysis = analyze_segment(seg.id, src, rate)?;
    if let Ok(mut c) = analysis_cache().lock()
        && c.entries.insert(key, analysis.clone()).is_none()
    {
        c.order.push_back(key);
        while c.order.len() > ANALYSIS_CACHE_ENTRIES {
            if let Some(old) = c.order.pop_front() {
                c.entries.remove(&old);
            }
        }
    }
    Ok(analysis)
}

/// 句子分析函数（可以带缓存）。
pub(crate) type Analyzer<'a> = aw_dsp::Analyzer<'a, WavSource>;

/// 给一串已就绪的句子（整章或前缀）做计划。
pub(crate) fn plan_segments(
    used: &[AssemblySegment],
    complete: bool,
    analyzer: &mut Analyzer<'_>,
) -> Result<Planned, AudioError> {
    let segments: Vec<Segment<WavSource>> = used.iter().map(dsp_segment).collect();
    let plan = plan_chapter_with(&segments, &PauseRules::default(), analyzer)?;
    Ok(Planned::new(plan, segments, complete))
}

/// 一章（或其就绪前缀）的计划，优先用缓存。
pub(crate) fn planned_chapter(
    project: &Path,
    input: &ChapterInput,
) -> Result<Arc<Planned>, AudioError> {
    let end = input.first_unready.unwrap_or(input.segments.len());
    let used = &input.segments[..end];
    let sig = signature(used);
    if let Some(hit) = cached(project, input.chapter_id, &sig) {
        return Ok(hit);
    }
    let planned = Arc::new(plan_segments(
        used,
        input.first_unready.is_none(),
        &mut cached_analysis,
    )?);
    remember(project, input.chapter_id, sig, planned.clone());
    Ok(planned)
}

/// 时间线上的一句（章内毫秒）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TimelineEntry {
    pub segment_id: i64,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// 章时间线。`complete` 为 false 时只含已就绪的前缀（播放到那里会等渲染）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChapterTimeline {
    pub entries: Vec<TimelineEntry>,
    pub complete: bool,
    /// 可播放部分的时长（整章时含章首、章尾停顿）。
    pub duration_ms: u64,
}

#[uniffi::export]
impl Project {
    /// 章时间线：每句在章内的起止毫秒（播放高亮、字幕用）。要读这一章的缓存音频，
    /// 第一次可能要几百毫秒（之后有缓存），请在后台线程调用。
    pub fn chapter_timeline(&self, chapter_id: i64) -> Result<ChapterTimeline, AudioError> {
        let (path, input) = load_from(self, chapter_id)?;
        let planned = planned_chapter(&path, &input)?;
        Ok(ChapterTimeline {
            entries: planned
                .plan
                .timeline
                .iter()
                .map(|e| TimelineEntry {
                    segment_id: e.segment_id,
                    start_ms: e.start_ms,
                    end_ms: e.end_ms,
                })
                .collect(),
            complete: planned.complete,
            duration_ms: planned.samples_to_ms(planned.limit),
        })
    }
}
