// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流：按块拉一章母带后的 PCM。人声沿用单声道母带，混音走与导出共享的双声道母带。
//!
//! 下一句还没就绪时返回 `WaitingForRender{segment_id}`（Swift 显示缓冲并调
//! `Renderer::hint_playback`）；之后再拉会重新读项目，就绪了就接着输出。
//!
//! 纯人声章增益：打开时整章已就绪，用整章精确测量（与导出逐位一致）；否则用增量响度计估计
//! “已就绪部分”的积分响度，前缀每延长一次只喂新增的样本，恢复开销与新增句数成正比
//! （句级分析有全局缓存，重做计划不读旧句子）。中途补齐后继续沿用增量估计，不再整章重测。
//!
//! 有音轨的章增益同样以纯人声为准，走同一套测量，加音轨不改变人声大小。整章还没测过且较长时，
//! 先测开头一段就开播，之后每块补测一段，增益平滑收敛到整章精确值；测完的结果留给下次打开。
//!
//! 已经播过的句子重新生成、改文字或失败时不阻塞播放（见 `stream_source`）；计划变了以后
//! 播放位置按“句子 + 句内偏移”换算到新计划（见 `stream_map`），纯人声在句中淡入，混音预热限幅器。

use std::sync::{Arc, Mutex, MutexGuard};

use aw_dsp::{ChapterMeter, MasteredStream, WavSource};

use crate::assemble::{Planned, StreamOptions};
use crate::audio_errors::AudioError;
use crate::export::MixedMaster;
use crate::mix::{MixIssue, Seam};
use crate::project::Project;
use crate::stream_map::{position, remap};
use crate::stream_source::StreamSource;

/// 有音轨的长章首次打开时先测这么多秒就开播，其余边播边测。
const FIRST_MEASURE_SECS: u64 = 60;
/// 边播边测时，每输出 1 秒最多补测多少秒人声（约占实时的百分之几）。
const MEASURE_AHEAD: u64 = 30;
/// `next_block` 的默认最大块长（毫秒）。
const DEFAULT_BLOCK_MS: u32 = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BlockState {
    /// `pcm_f32le` 里有音频。
    Audio,
    /// 下一句还没就绪（未渲染、失败或缓存丢失），稍后再拉。
    WaitingForRender { segment_id: i64 },
    /// 章结束。
    End,
}

/// 一块音频：小端 f32，双声道时每帧按左、右交错。`start_ms`/`end_ms` 是章内位置。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AudioBlock {
    pub pcm_f32le: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u32,
    pub start_frame: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub state: BlockState,
}

enum Master {
    Mono(Box<MasteredStream<'static, WavSource>>),
    Stereo(Box<MixedMaster>),
}

impl Master {
    fn channels(&self) -> u32 {
        match self {
            Self::Mono(_) => 1,
            Self::Stereo(_) => 2,
        }
    }

    fn read(&mut self, frames: usize) -> Result<Vec<f32>, AudioError> {
        let pcm = match self {
            Self::Mono(s) => s.next_block(frames)?,
            Self::Stereo(s) => s.next_block(frames)?,
        }
        .unwrap_or_default();
        let channels = self.channels() as usize;
        if pcm.is_empty() || !pcm.len().is_multiple_of(channels) || pcm.len() / channels > frames {
            return Err(AudioError::Audio {
                segment_id: None,
                message: "母带返回的音频帧数与播放计划不符".into(),
            });
        }
        Ok(pcm)
    }
}

struct State {
    planned: Arc<Planned>,
    stream: Master,
    /// 播放位置（章内帧）。可能超过当前前缀的 `limit`（从未就绪处打开时）。
    position: u64,
    /// 增量响度计，量的是 `planned.basis()`。`None` 表示直接用整章精确测量。
    meter: Option<ChapterMeter>,
    /// 响度计从头量的就是当前这份整章计划，量完可以当作精确值保存。
    exact: bool,
    /// 已经输出过音频，换计划时要与之前衔接。
    emitted: bool,
    source: StreamSource,
}

/// 第一遍的响度。有响度计时补量到新的 `limit`（采样率变了就重来），有音轨时最多先补一分钟。
fn loudness(planned: &Planned, meter: &mut Option<ChapterMeter>) -> Result<f64, AudioError> {
    let basis = planned.basis();
    let Some(m) = meter else {
        return Ok(basis.measured(&|| false)?);
    };
    if m.sample_rate() != basis.sample_rate() {
        *m = ChapterMeter::new(basis.sample_rate())?;
    }
    let mut to = basis.limit;
    if planned.mix.is_some() {
        to = to.min(m.fed() + FIRST_MEASURE_SECS * u64::from(basis.sample_rate()));
    }
    m.feed_to(&basis.plan, &basis.segments, to)?;
    Ok(m.lufs()?)
}

/// 用计划建第二遍的流并跳到 `position`。
fn master(
    planned: &Planned,
    position: u64,
    lufs: f64,
    previous: Option<(&MixedMaster, Seam)>,
) -> Result<Master, AudioError> {
    if planned.mix.is_some() {
        return Ok(Master::Stereo(Box::new(MixedMaster::playback(
            planned, position, lufs, previous,
        )?)));
    }
    let mut stream = MasteredStream::owned(planned.plan.clone(), planned.segments.clone(), lufs);
    stream.skip_to(position.min(planned.limit))?;
    Ok(Master::Mono(Box::new(stream)))
}

impl State {
    /// 打开时整章已就绪用整章精确测量，否则用增量响度计。有音轨的长章没测过时也用响度计，先开播。
    fn open(
        source: StreamSource,
        planned: Arc<Planned>,
        position: u64,
    ) -> Result<Self, AudioError> {
        let basis = planned.basis();
        let rate = u64::from(basis.sample_rate());
        let long = basis.known_lufs().is_none() && basis.limit > 2 * FIRST_MEASURE_SECS * rate;
        let exact = planned.complete && planned.mix.is_some() && long;
        let mut meter = if planned.complete && !exact {
            None
        } else {
            Some(ChapterMeter::new(basis.sample_rate())?)
        };
        let lufs = loudness(&planned, &mut meter)?;
        let stream = master(&planned, position, lufs, None)?;
        Ok(Self {
            planned,
            stream,
            position,
            meter,
            exact,
            emitted: false,
            source,
        })
    }

    /// 换成新计划：播放位置和已测响度的位置都按句子换算到新计划。
    fn replan(&mut self, planned: Arc<Planned>) -> Result<(), AudioError> {
        let offset = remap(&self.planned, &planned, self.position);
        let position = if planned.complete {
            offset.min(planned.limit)
        } else {
            offset
        };
        let (old, new) = (self.planned.basis(), planned.basis());
        let mut meter = match self.meter.take() {
            Some(mut m) => {
                m.set_fed(remap(old, new, m.fed()).min(new.limit));
                Some(m)
            }
            None => Some(ChapterMeter::new(new.sample_rate())?),
        };
        let lufs = loudness(&planned, &mut meter)?;
        let previous = match (&self.stream, &self.planned.mix) {
            (Master::Stereo(old), Some(bus)) if self.emitted => Some((
                old.as_ref(),
                Seam {
                    bus: bus.clone(),
                    at: position,
                    old_at: self.position,
                },
            )),
            _ => None,
        };
        let stream = master(&planned, position, lufs, previous)?;
        self.stream = stream;
        self.meter = meter;
        self.exact = false;
        self.planned = planned;
        self.position = position;
        Ok(())
    }

    /// 有音轨的长章边播边补测，量随输出成比例。量完整章后记住精确值。
    fn measure_ahead(&mut self, frames: u64) -> Result<(), AudioError> {
        let (Master::Stereo(stream), Some(meter)) = (&mut self.stream, &mut self.meter) else {
            return Ok(());
        };
        let basis = self.planned.basis();
        if meter.fed() >= basis.limit {
            return Ok(());
        }
        let ahead = frames * MEASURE_AHEAD * u64::from(basis.sample_rate())
            / u64::from(self.planned.sample_rate());
        meter.feed_to(
            &basis.plan,
            &basis.segments,
            basis.limit.min(meter.fed() + ahead.max(1)),
        )?;
        let lufs = meter.lufs()?;
        stream.set_loudness(lufs);
        if self.exact && meter.fed() >= basis.limit {
            basis.remember_lufs(lufs);
        }
        Ok(())
    }

    /// 新计划和当前的是否一样（LRU 淘汰后重建的计划内容相同，不必换流）。
    fn same_plan(&self, other: &Planned) -> bool {
        self.planned.mix.is_none()
            && other.mix.is_none()
            && self.planned.complete == other.complete
            && self.planned.limit == other.limit
            && *self.planned.plan == *other.plan
    }

    fn ms(&self, frame: u64) -> u64 {
        (u128::from(frame) * 1000 / u128::from(self.planned.sample_rate())) as u64
    }

    fn block(&self, pcm: Vec<f32>, start: u64, state: BlockState) -> AudioBlock {
        AudioBlock {
            pcm_f32le: pcm.iter().flat_map(|v| v.to_le_bytes()).collect(),
            sample_rate: self.planned.sample_rate(),
            channels: self.stream.channels(),
            start_frame: start,
            start_ms: self.ms(start),
            end_ms: self.ms(self.position),
            state,
        }
    }
}

/// 一章的播放拉流。线程安全，但同一时间只应有一个调用方在拉。
#[derive(uniffi::Object)]
pub struct ChapterStream {
    project: Arc<Project>,
    state: Mutex<State>,
}

impl ChapterStream {
    fn lock(&self) -> Result<MutexGuard<'_, State>, AudioError> {
        self.state.lock().map_err(|_| AudioError::Invalid {
            message: "播放流状态损坏".into(),
        })
    }

    /// 从上次停下的地方往后读项目。前缀变了就换新流，还是没就绪则返回那一句。
    fn refresh(&self, state: &mut State) -> Result<Option<i64>, AudioError> {
        if state.source.refresh(&self.project, &state.planned)? {
            let planned = state.source.planned()?;
            if !Arc::ptr_eq(&planned, &state.planned) && !state.same_plan(&planned) {
                state.replan(planned)?;
            }
        }
        let waiting = state.source.waiting();
        Ok(waiting.filter(|_| state.position >= state.planned.limit))
    }
}

#[uniffi::export]
impl ChapterStream {
    /// 打开一章，从 `start_ms` 开始。要读已就绪句子的缓存音频做计划和测响度（有缓存时很快），
    /// 请在后台线程调用。纯人声从 `WaitingForRender` 恢复只处理新就绪的句子。
    #[uniffi::constructor]
    pub fn open(
        project: Arc<Project>,
        chapter_id: i64,
        start_ms: u64,
    ) -> Result<Arc<Self>, AudioError> {
        Self::open_with(project, chapter_id, start_ms, StreamOptions::default())
    }

    /// 同 `open`，可以选择跳过合成失败的句子（`StreamOptions::skip_failed`，播放用）。
    /// 时间线请用同样选项的 `Project::chapter_timeline_with`。
    #[uniffi::constructor]
    pub fn open_with(
        project: Arc<Project>,
        chapter_id: i64,
        start_ms: u64,
        opts: StreamOptions,
    ) -> Result<Arc<Self>, AudioError> {
        let mut source = StreamSource::load(&project, chapter_id, opts)?;
        let planned = source.planned()?;
        let position = position(&planned, start_ms, 1000);
        let state = State::open(source, planned, position)?;
        Ok(Arc::new(Self {
            project,
            state: Mutex::new(state),
        }))
    }

    /// 当前计划里放不进来的音轨（缺素材的已静音，人声照常），含播放途中素材读不出的。
    /// 没有问题时为空。
    pub fn mix_issues(&self) -> Result<Vec<MixIssue>, AudioError> {
        let state = self.lock()?;
        let bus = state.planned.mix.as_ref();
        Ok(bus.map(|b| b.issues()).unwrap_or_default())
    }

    /// 从另一条流的精确帧位置接续，跨格式时按源采样率换算。混音复用测量结果并预热限幅器。
    pub fn seek_frame(&self, frame: u64, source_rate: u32) -> Result<(), AudioError> {
        if source_rate == 0 {
            return Err(AudioError::Invalid {
                message: "播放采样率不能为零".into(),
            });
        }
        let state = &mut *self.lock()?;
        let target = position(&state.planned, frame, source_rate);
        match &mut state.stream {
            Master::Stereo(stream) => stream.seek(target)?,
            Master::Mono(_) => {
                let lufs = loudness(&state.planned, &mut state.meter)?;
                state.stream = master(&state.planned, target, lufs, None)?;
            }
        }
        state.emitted = false;
        state.position = target;
        Ok(())
    }

    /// 拉下一块，最长 `max_ms` 毫秒（0 视为 20000）。
    pub fn next_block(&self, max_ms: u32) -> Result<AudioBlock, AudioError> {
        let mut state = self.lock()?;
        let max_ms = if max_ms == 0 {
            DEFAULT_BLOCK_MS
        } else {
            max_ms
        };
        if state.position >= state.planned.limit {
            if state.planned.complete {
                let start = state.position;
                return Ok(state.block(Vec::new(), start, BlockState::End));
            }
            // 刷新可能按句子重新对齐播放位置，块的起点用对齐后的位置
            let refreshed = self.refresh(&mut state)?;
            let start = state.position;
            if let Some(segment_id) = refreshed {
                return Ok(state.block(
                    Vec::new(),
                    start,
                    BlockState::WaitingForRender { segment_id },
                ));
            }
            if state.position >= state.planned.limit {
                return Ok(state.block(Vec::new(), start, BlockState::End));
            }
        }
        let start = state.position;
        let max = (u64::from(state.planned.sample_rate()) * u64::from(max_ms) / 1000).max(1);
        let want = max.min(state.planned.limit - state.position);
        let pcm = state.stream.read(want as usize)?;
        let frames = pcm.len() as u64 / u64::from(state.stream.channels());
        state.position += frames;
        state.emitted = true;
        state.measure_ahead(frames)?;
        Ok(state.block(pcm, start, BlockState::Audio))
    }
}
