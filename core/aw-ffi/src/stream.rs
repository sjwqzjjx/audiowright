// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流：按块拉一章母带后的 PCM。和导出走同一份计划与 `MasteredStream`，
//! 全部就绪时样本与导出前的 PCM 逐位相同。
//!
//! 下一句还没就绪时返回 `WaitingForRender{segment_id}`（Swift 显示缓冲并调
//! `Renderer::hint_playback`）；之后再拉会重新读项目，就绪了就接着输出。
//!
//! 章增益：打开时整章已就绪，用整章精确测量（与导出逐位一致）；否则用增量响度计估计
//! “已就绪部分”的积分响度，前缀每延长一次只喂新增的样本，恢复开销与新增句数成正比
//! （句级分析有全局缓存，重做计划不读旧句子）。中途补齐后继续沿用增量估计，不再整章重测。
//!
//! 已经播过的句子重新生成、改文字或失败时不阻塞播放（见 `stream_source`）；计划变了以后
//! 播放位置按“句子 + 句内偏移”换算到新计划（见 `stream_map`），落在句中时 10 ms 淡入。

use std::sync::{Arc, Mutex, MutexGuard};

use aw_dsp::{ChapterMeter, MasteredStream, WavSource};

use crate::assemble::{Planned, StreamOptions};
use crate::audio_errors::AudioError;
use crate::project::Project;
use crate::stream_map::remap;
use crate::stream_source::StreamSource;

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

/// 一块音频：单声道 f32 小端。`start_ms`/`end_ms` 是章内位置。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AudioBlock {
    pub pcm_f32le: Vec<u8>,
    pub sample_rate: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub state: BlockState,
}

struct State {
    planned: Arc<Planned>,
    stream: MasteredStream<'static, WavSource>,
    /// 播放位置（章内样本）。可能超过当前前缀的 `limit`（从未就绪处打开时）。
    position: u64,
    /// 增量响度计；`None` 表示打开时整章已就绪，用整章精确测量。
    meter: Option<ChapterMeter>,
    source: StreamSource,
}

/// 用计划建第二遍的流并跳到 `position`。有响度计时只补喂到新的 `limit`（采样率变了就重来）。
fn master(
    planned: &Planned,
    position: u64,
    meter: &mut Option<ChapterMeter>,
) -> Result<MasteredStream<'static, WavSource>, AudioError> {
    let measured = match meter {
        None => planned.measured(&|| false)?,
        Some(m) => {
            if m.sample_rate() != planned.sample_rate() {
                *m = ChapterMeter::new(planned.sample_rate())?;
            }
            m.feed_to(&planned.plan, &planned.segments, planned.limit)?;
            m.lufs()?
        }
    };
    let mut stream =
        MasteredStream::owned(planned.plan.clone(), planned.segments.clone(), measured);
    stream.skip_to(position.min(planned.limit))?;
    Ok(stream)
}

impl State {
    /// 打开时整章已就绪用整章精确测量，否则用增量响度计。
    fn open(
        source: StreamSource,
        planned: Arc<Planned>,
        position: u64,
    ) -> Result<Self, AudioError> {
        let mut meter = if planned.complete {
            None
        } else {
            Some(ChapterMeter::new(planned.sample_rate())?)
        };
        let stream = master(&planned, position, &mut meter)?;
        Ok(Self {
            planned,
            stream,
            position,
            meter,
            source,
        })
    }

    /// 换成新计划：播放位置和已测响度的位置都按句子换算到新计划（句中起播会淡入）。
    fn replan(&mut self, planned: Arc<Planned>) -> Result<(), AudioError> {
        let position = remap(&self.planned, &planned, self.position);
        let mut meter = match self.meter.take() {
            Some(mut m) => {
                m.set_fed(remap(&self.planned, &planned, m.fed()).min(planned.limit));
                Some(m)
            }
            None => Some(ChapterMeter::new(planned.sample_rate())?),
        };
        self.stream = master(&planned, position, &mut meter)?;
        self.meter = meter;
        self.planned = planned;
        self.position = position;
        Ok(())
    }

    /// 新计划和当前的是否一样（LRU 淘汰后重建的计划内容相同，不必换流）。
    fn same_plan(&self, other: &Planned) -> bool {
        self.planned.complete == other.complete
            && self.planned.limit == other.limit
            && *self.planned.plan == *other.plan
    }

    fn ms(&self, samples: u64) -> u64 {
        self.planned.samples_to_ms(samples)
    }

    fn block(&self, pcm: Vec<f32>, start: u64, state: BlockState) -> AudioBlock {
        AudioBlock {
            pcm_f32le: pcm.iter().flat_map(|v| v.to_le_bytes()).collect(),
            sample_rate: self.planned.sample_rate(),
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

    /// 到了当前前缀的末尾：从上次停下的地方往后读项目。前缀变了就换新流（只补喂新增部分的
    /// 响度）；还是没就绪返回那一句。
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
    /// 请在后台线程调用。之后从 `WaitingForRender` 恢复只处理新就绪的句子。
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
        let position = start_ms * u64::from(planned.sample_rate()) / 1000;
        let state = State::open(source, planned, position)?;
        Ok(Arc::new(Self {
            project,
            state: Mutex::new(state),
        }))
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
        let pcm = state.stream.next_block(want as usize)?.unwrap_or_default();
        state.position += pcm.len() as u64;
        if pcm.is_empty() {
            // 计划总长与流输出不一致（不应发生）：当作章结束，避免调用方空转
            state.position = state.planned.limit;
            return Ok(state.block(pcm, start, BlockState::End));
        }
        Ok(state.block(pcm, start, BlockState::Audio))
    }
}
