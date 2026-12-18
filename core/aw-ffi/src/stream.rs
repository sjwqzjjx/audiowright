// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流：按块拉一章母带后的 PCM。和导出走同一份计划与 `MasteredStream`，
//! 全部就绪时样本与导出前的 PCM 逐位相同。
//!
//! 下一句还没就绪时返回 `WaitingForRender{segment_id}`（Swift 显示缓冲并调
//! `Renderer::hint_playback`）；之后再拉会重新读项目，就绪了就接着输出。未全部就绪时
//! 章增益用“已就绪部分”的积分响度估计，全部就绪后与导出一致。

use std::sync::{Arc, Mutex, MutexGuard};

use aw_dsp::{MasteredStream, WavSource};

use crate::assemble::{Planned, load_from, planned_chapter};
use crate::audio_errors::AudioError;
use crate::project::Project;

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
}

impl State {
    fn new(planned: Arc<Planned>, position: u64) -> Result<Self, AudioError> {
        let measured = planned.measured(&|| false)?;
        let mut stream =
            MasteredStream::owned(planned.plan.clone(), planned.segments.clone(), measured);
        stream.skip_to(position.min(planned.limit))?;
        Ok(Self {
            planned,
            stream,
            position,
        })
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
    chapter_id: i64,
    state: Mutex<State>,
}

impl ChapterStream {
    fn lock(&self) -> Result<MutexGuard<'_, State>, AudioError> {
        self.state.lock().map_err(|_| AudioError::Invalid {
            message: "播放流状态损坏".into(),
        })
    }

    /// 到了当前前缀的末尾：重新读项目。计划变了就换新流；还是没就绪返回那一句。
    fn refresh(&self, state: &mut State) -> Result<Option<i64>, AudioError> {
        let (path, input) = load_from(&self.project, self.chapter_id)?;
        let planned = planned_chapter(&path, &input)?;
        if !Arc::ptr_eq(&planned, &state.planned) {
            *state = State::new(planned, state.position)?;
        }
        let waiting = input.first_unready.map(|i| input.segments[i].id);
        Ok(waiting.filter(|_| state.position >= state.planned.limit))
    }
}

#[uniffi::export]
impl ChapterStream {
    /// 打开一章，从 `start_ms` 开始。要读已就绪句子的缓存音频做计划和测响度（有缓存时很快），
    /// 请在后台线程调用。
    #[uniffi::constructor]
    pub fn open(
        project: Arc<Project>,
        chapter_id: i64,
        start_ms: u64,
    ) -> Result<Arc<Self>, AudioError> {
        let (path, input) = load_from(&project, chapter_id)?;
        let planned = planned_chapter(&path, &input)?;
        let position = start_ms * u64::from(planned.sample_rate()) / 1000;
        let state = State::new(planned, position)?;
        Ok(Arc::new(Self {
            project,
            chapter_id,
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
        let start = state.position;
        if state.position >= state.planned.limit {
            if state.planned.complete {
                return Ok(state.block(Vec::new(), start, BlockState::End));
            }
            if let Some(segment_id) = self.refresh(&mut state)? {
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
