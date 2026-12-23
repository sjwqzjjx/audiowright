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
    ChannelLayout, ChapterLevels, ChapterPlan, DEFAULT_SAMPLE_RATE, DspError, PROJECT_RATE,
    PauseRules, Segment, SegmentAnalysis, SegmentKind as DspKind, TrackRef, WavSource,
    analyze_segment, measure_chapter_levels_cancellable, plan_chapter_at_rate_with,
    plan_chapter_with,
};
use aw_project::{AssemblySegment, SegmentKind, SegmentStatus};

use crate::audio_errors::AudioError;
use crate::mix::Sounds;
use crate::project::Project;

/// LRU 里最多缓存的章数。
const PLAN_CACHE_CHAPTERS: usize = 16;
/// 句级分析缓存最多条数（每条约 100 字节，20 万条约 20 MB），满了按先进先出淘汰。
const ANALYSIS_CACHE_ENTRIES: usize = 200_000;

/// 播放流 / 时间线的选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Record)]
pub struct StreamOptions {
    /// 合成失败的句子当作不存在（前后句之间是正常停顿），不让播放卡在它那里。
    /// 只给播放用；导出仍然对失败句报 NotReady。
    pub skip_failed: bool,
}

/// 从项目读出的一章：已去掉就绪的空白句（跳过模式下还去掉了失败句）。
pub(crate) struct ChapterInput {
    pub mix: crate::mix::MixPlan,
    pub chapter_id: i64,
    pub segments: Vec<AssemblySegment>,
    /// 第一句没有可用音频的有声句（未渲染、失败、缓存文件丢失）。
    pub first_unready: Option<usize>,
    /// 跳过模式下去掉的失败句（按章内顺序）。
    pub skipped: Vec<AssemblySegment>,
}

pub(crate) fn needs_audio(s: &AssemblySegment) -> bool {
    s.kind != SegmentKind::Pause
}

/// 就绪的空白句不进拼接（渲染器不给它写缓存）；`skip_failed` 时失败句也不进。
pub(crate) fn kept(s: &AssemblySegment, skip_failed: bool) -> bool {
    let blank_ready = needs_audio(s) && s.blank && s.status == SegmentStatus::Ready;
    !blank_ready && !skipped(s, skip_failed)
}

/// 跳过模式下要去掉的失败句。
pub(crate) fn skipped(s: &AssemblySegment, skip_failed: bool) -> bool {
    skip_failed && needs_audio(s) && s.status == SegmentStatus::Failed
}

/// 留下的句子里没有可用音频的有声句（未渲染、失败、缓存文件丢失）。
pub(crate) fn unready(s: &AssemblySegment) -> bool {
    needs_audio(s) && s.audio_path.is_none()
}

/// 读一章的拼接输入（导出口径：失败句算未就绪）。
pub(crate) fn load_chapter(
    project: &aw_project::Project,
    chapter_id: i64,
) -> Result<ChapterInput, AudioError> {
    load_chapter_with(project, chapter_id, StreamOptions::default())
}

/// 读一章的拼接输入。
pub(crate) fn load_chapter_with(
    project: &aw_project::Project,
    chapter_id: i64,
    opts: StreamOptions,
) -> Result<ChapterInput, AudioError> {
    if !project.has_chapter(chapter_id)? {
        return Err(AudioError::Invalid {
            message: format!("章不存在：{chapter_id}"),
        });
    }
    let (skipped, rest): (Vec<_>, Vec<_>) = project
        .assembly_segments(chapter_id)?
        .into_iter()
        .partition(|s| skipped(s, opts.skip_failed));
    let segments: Vec<AssemblySegment> = rest.into_iter().filter(|s| kept(s, false)).collect();
    let first_unready = segments.iter().position(unready);
    Ok(ChapterInput {
        mix: crate::mix::MixPlan::load(project, chapter_id)?,
        chapter_id,
        segments,
        first_unready,
        skipped,
    })
}

/// 先在 FFI 项目锁里读输入，放锁以后再做计划（计划要读音频文件）。
pub(crate) fn load_from(
    project: &Project,
    chapter_id: i64,
    opts: StreamOptions,
) -> Result<(PathBuf, ChapterInput), AudioError> {
    let guard = project.lock()?;
    let input = load_chapter_with(&guard, chapter_id, opts)?;
    Ok((guard.path().to_path_buf(), input))
}

/// 一句里影响拼接结果的全部输入。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    id: i64,
    track: Option<TrackRef>,
    kind: SegmentKind,
    para_idx: u32,
    pause_ms: Option<u32>,
    audio_path: Option<PathBuf>,
}

fn track(s: &AssemblySegment) -> Option<TrackRef> {
    Some(TrackRef {
        character_id: s.character_id,
        text_uid: s.text_uid.clone(),
        para_uid: s.para_uid.clone(),
        text_version: s.text_version,
        rev: s.rev,
        cache_key: s.audio_path.as_ref()?.file_stem()?.to_str()?.to_owned(),
        layout: ChannelLayout::Mono,
    })
}

fn signature(segments: &[AssemblySegment]) -> Vec<Signature> {
    segments
        .iter()
        .map(|s| Signature {
            id: s.id,
            track: track(s),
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
    pub mix: Option<Arc<crate::mix::MixBus>>,
    /// 有混音时，同一批句子按纯人声做的计划。章增益以它为准，见 [`Planned::basis`]。
    pub voice: Option<Arc<Planned>>,
    pub plan: Arc<ChapterPlan>,
    pub segments: Arc<[Segment<WavSource>]>,
    /// 整章都就绪。
    pub complete: bool,
    /// 可以输出的样本数：整章时等于总长；前缀时到前缀最后一句结束。
    pub limit: u64,
    /// 第一遍的测量值（积分响度和 RMS，与响度预设无关；增益在开流时按预设算）。
    measured: OnceLock<ChapterLevels>,
    /// 播放途中分段测完的整章积分响度，与一次测完逐位相同。
    lufs: OnceLock<f64>,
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
            mix: None,
            voice: None,
            plan: Arc::new(plan),
            segments: segments.into(),
            complete,
            limit,
            measured: OnceLock::new(),
            lufs: OnceLock::new(),
        }
    }

    /// 标准响度的测量对象。口径：章增益只由纯人声决定，按单声道测到 -18 LUFS，
    /// 单声道人声放进双声道时左右各取原值、不减 3.01 dB。于是有无音轨、单声道还是双声道，
    /// 人声每声道一样响，加配乐或静音音轨也不会让人声忽大忽小；配乐相对人声的大小由音轨
    /// 增益决定，峰值由限幅器保证。ACX 和播客按平台要求测量整份成品，不用这个口径。
    pub fn basis(&self) -> &Planned {
        self.voice.as_deref().unwrap_or(self)
    }

    /// 已经测过的积分响度。
    pub fn known_lufs(&self) -> Option<f64> {
        let full = self.measured.get().map(|l| l.lufs);
        full.or_else(|| self.lufs.get().copied())
    }

    /// 记下分段测完的整章积分响度，之后打开不再测。
    pub fn remember_lufs(&self, lufs: f64) {
        let _ = self.lufs.set(lufs);
    }

    /// 积分响度（第一遍），算过就直接用。前缀计划时是“已就绪部分”的估计值。
    pub fn measured(&self, stop: &dyn Fn() -> bool) -> Result<f64, DspError> {
        match self.known_lufs() {
            Some(lufs) => Ok(lufs),
            None => Ok(self.levels(stop)?.lufs),
        }
    }

    /// 积分响度和 RMS（第一遍，一次测出），算过就直接用。
    pub fn levels(&self, stop: &dyn Fn() -> bool) -> Result<ChapterLevels, DspError> {
        if let Some(&v) = self.measured.get() {
            return Ok(v);
        }
        let v = measure_chapter_levels_cancellable(&self.plan, &self.segments, stop)?;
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

fn cached(
    project: &Path,
    chapter_id: i64,
    sig: &[Signature],
    complete: bool,
) -> Option<Arc<Planned>> {
    let mut lru = cache().lock().ok()?;
    let pos = lru
        .iter()
        .position(|e| e.chapter_id == chapter_id && e.project == project)?;
    let entry = lru.remove(pos)?;
    // 跳过失败的末句时，前缀和整章的签名相同，但章尾停顿和结束状态不同。
    let hit = (entry.planned.complete == complete && entry.signature == sig)
        .then(|| entry.planned.clone());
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

/// 句级分析缓存的键：(项目目录 + 缓存文件名 + 文件长度与修改时间) 的哈希、处理采样率。
/// 不用完整路径：导出读的是同名的快照硬链接（与原文件共享长度和修改时间），也要命中播放时的
/// 分析结果；同名文件被重写（长度或时间变了）则不命中。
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
    let path = &src.path;
    // 项目目录：路径里最后一个 `cache` 目录的上一级（音频缓存和导出快照都在它下面）
    let root = path
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "cache"))
        .and_then(Path::parent);
    match (root, path.file_name()) {
        (Some(root), Some(name)) => {
            root.hash(&mut h);
            name.hash(&mut h);
        }
        _ => path.hash(&mut h),
    }
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut h);
        meta.modified().ok().hash(&mut h);
    }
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
    known_rate: Option<u32>,
    analyzer: &mut Analyzer<'_>,
) -> Result<Planned, DspError> {
    let segments: Vec<Segment<WavSource>> = used.iter().map(dsp_segment).collect();
    let rules = PauseRules::default();
    let mut plan = match known_rate {
        Some(rate) => plan_chapter_at_rate_with(&segments, &rules, rate, analyzer)?,
        None => plan_chapter_with(&segments, &rules, analyzer)?,
    };
    for item in &mut plan.items {
        item.track = track(&used[item.segment_index]);
    }
    Ok(Planned::new(plan, segments, complete))
}

/// 混音总线（48 kHz）用的句子分析。原生 24 kHz 的句子沿用纯人声的分析结果再换算，
/// 裁剪和句增益与纯人声一致，也省去重采样后再分析一遍。
pub(crate) fn bus_analysis(
    seg: &Segment<WavSource>,
    src: &WavSource,
    rate: u32,
    analyzer: &mut Analyzer<'_>,
) -> Result<SegmentAnalysis, DspError> {
    let native = analyzer(seg, src, DEFAULT_SAMPLE_RATE)?;
    if rate == PROJECT_RATE && native.plan.source_rate == DEFAULT_SAMPLE_RATE {
        return Ok(native.doubled());
    }
    analyzer(seg, src, rate)
}

/// 混音计划：工程时钟上的人声、音轨总线，以及决定章增益的纯人声计划。试听用，缺素材只静音那一轨。
pub(crate) fn plan_mixed(
    used: &[AssemblySegment],
    horizon: Option<u32>,
    mix: &crate::mix::MixPlan,
    voice: Arc<Planned>,
    analyzer: &mut Analyzer<'_>,
) -> Result<Planned, DspError> {
    let mut planned = plan_segments(
        used,
        horizon.is_none(),
        Some(PROJECT_RATE),
        &mut |seg, src, rate| bus_analysis(seg, src, rate, analyzer),
    )?;
    mix.attach(&mut planned, used, horizon, Sounds::Playback, &|| false)?;
    planned.voice = Some(voice);
    Ok(planned)
}

/// 一章（或其就绪前缀）的计划，优先用缓存。
pub(crate) fn planned_chapter(
    project: &Path,
    input: &ChapterInput,
) -> Result<Arc<Planned>, AudioError> {
    let voice = planned_voice(project, input)?;
    if input.mix.is_empty() {
        return Ok(voice);
    }
    let end = input.first_unready.unwrap_or(input.segments.len());
    let horizon = input.first_unready.map(|i| input.segments[i].idx);
    Ok(Arc::new(plan_mixed(
        &input.segments[..end],
        horizon,
        &input.mix,
        voice,
        &mut cached_analysis,
    )?))
}

/// 同 [`planned_chapter`]，不含音轨。
pub(crate) fn planned_voice(
    project: &Path,
    input: &ChapterInput,
) -> Result<Arc<Planned>, AudioError> {
    let end = input.first_unready.unwrap_or(input.segments.len());
    let used = &input.segments[..end];
    let sig = signature(used);
    let complete = input.first_unready.is_none();
    if let Some(hit) = cached(project, input.chapter_id, &sig, complete) {
        return Ok(hit);
    }
    let planned = Arc::new(plan_segments(used, complete, None, &mut cached_analysis)?);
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

/// 播放时跳过的失败句：`at_ms` 是它原来所在的位置（下一句的起点；后面没有句子时是可播放部分的末尾）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SkippedSegment {
    pub segment_id: i64,
    /// 章内第几句（从 1 起，和界面上的句号一致）。
    pub segment_index: u32,
    pub at_ms: u64,
}

/// 章时间线。`complete` 为 false 时只含已就绪的前缀（播放到那里会等渲染）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChapterTimeline {
    pub entries: Vec<TimelineEntry>,
    pub complete: bool,
    /// 可播放部分的时长（整章时含章首、章尾停顿）。
    pub duration_ms: u64,
    /// 跳过模式下可播放部分里被跳过的失败句（按顺序）；默认模式为空。
    pub skipped: Vec<SkippedSegment>,
    /// 按当前跳过规则，阻止时间线继续延伸的第一句。整章可播时为空。
    pub first_unready_id: Option<i64>,
}

/// 可播放部分里被跳过的失败句及其位置。
fn skipped_entries(input: &ChapterInput, planned: &Planned) -> Vec<SkippedSegment> {
    let end = input.first_unready.unwrap_or(input.segments.len());
    let used = &input.segments[..end];
    let limit_idx = input.segments.get(end).map(|s| s.idx);
    let starts: HashMap<i64, u64> = planned
        .plan
        .timeline
        .iter()
        .map(|e| (e.segment_id, e.start_ms))
        .collect();
    let duration = planned.samples_to_ms(planned.limit);
    input
        .skipped
        .iter()
        .filter(|s| limit_idx.is_none_or(|l| s.idx < l))
        .map(|s| {
            let at_ms = used
                .iter()
                .filter(|u| u.idx > s.idx)
                .find_map(|u| starts.get(&u.id).copied())
                .unwrap_or(duration);
            SkippedSegment {
                segment_id: s.id,
                segment_index: s.idx + 1,
                at_ms,
            }
        })
        .collect()
}

#[uniffi::export]
impl Project {
    /// 章时间线（导出口径：失败句算未就绪）。见 `chapter_timeline_with`。
    pub fn chapter_timeline(&self, chapter_id: i64) -> Result<ChapterTimeline, AudioError> {
        self.chapter_timeline_with(chapter_id, StreamOptions::default())
    }

    /// 章时间线：每句在章内的起止毫秒（播放高亮、字幕用）。要读这一章的缓存音频，
    /// 第一次可能要几百毫秒（之后有缓存），请在后台线程调用。
    /// 和 `ChapterStream::open_with` 用同样的 `opts`，两者的计划才一致。
    pub fn chapter_timeline_with(
        &self,
        chapter_id: i64,
        opts: StreamOptions,
    ) -> Result<ChapterTimeline, AudioError> {
        let (path, input) = load_from(self, chapter_id, opts)?;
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
            skipped: skipped_entries(&input, &planned),
            first_unready_id: input.first_unready.map(|i| input.segments[i].id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 导出读的快照是同名硬链接：分析缓存按项目目录 + 文件名命中播放时的结果；
    /// 采样率不同、别的项目、文件被重写都分开。
    #[test]
    fn analysis_key_ignores_snapshot_directory() {
        let dir = tempfile::tempdir().unwrap();
        let live_path = dir.path().join("p/cache/audio/ab/abcdef.wav");
        let snap_path = dir.path().join("p/cache/exports/snapshot-1/abcdef.wav");
        std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(snap_path.parent().unwrap()).unwrap();
        std::fs::write(&live_path, b"wav").unwrap();
        std::fs::hard_link(&live_path, &snap_path).unwrap();
        let live = WavSource::new(live_path.clone());
        let snap = WavSource::new(snap_path);
        let other_project = WavSource::new(dir.path().join("q/cache/audio/ab/abcdef.wav"));
        assert_eq!(analysis_key(&live, 48_000), analysis_key(&snap, 48_000));
        assert_ne!(analysis_key(&live, 48_000), analysis_key(&snap, 44_100));
        assert_ne!(
            analysis_key(&live, 48_000),
            analysis_key(&other_project, 48_000)
        );
        let before = analysis_key(&live, 48_000);
        std::fs::remove_file(&live_path).unwrap();
        std::fs::write(&live_path, b"rewritten").unwrap();
        assert_ne!(analysis_key(&live, 48_000), before);
    }
}
