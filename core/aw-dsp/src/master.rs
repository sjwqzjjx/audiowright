// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章节母带：第一遍测整章积分响度，第二遍乘章增益（拉到 -18 LUFS，夹 ±10 dB）再过限幅器。

use std::collections::VecDeque;

use crate::DspError;
use crate::limiter::Limiter;
use crate::loudness::db_to_linear;
use crate::plan::{ChapterPlan, Segment};
use crate::render::{PreMasterStream, measure_chapter};
use crate::source::SegmentSource;

pub const CHAPTER_TARGET_LUFS: f64 = -18.0;
pub const CHAPTER_GAIN_LIMIT_DB: f64 = 10.0;

/// 章增益（dB）。整章静音（负无穷）或测不出时为 0。
pub fn chapter_gain_db(measured_lufs: f64) -> f64 {
    if !measured_lufs.is_finite() {
        return 0.0;
    }
    (CHAPTER_TARGET_LUFS - measured_lufs).clamp(-CHAPTER_GAIN_LIMIT_DB, CHAPTER_GAIN_LIMIT_DB)
}

/// 第二遍：母带后的样本流。
pub struct MasteredStream<'a, S> {
    pre: PreMasterStream<'a, S>,
    limiter: Limiter,
    gain: f32,
    gain_db: f64,
    measured_lufs: f64,
    ready: VecDeque<f32>,
    flushed: bool,
}

/// 先流式测一遍整章响度，再返回第二遍的流。
pub fn master_chapter<'a, S: SegmentSource>(
    plan: &'a ChapterPlan,
    segments: &'a [Segment<S>],
) -> Result<MasteredStream<'a, S>, DspError> {
    let measured = measure_chapter(plan, segments)?;
    Ok(MasteredStream::with_measured(plan, segments, measured))
}

impl<'a, S: SegmentSource> MasteredStream<'a, S> {
    /// 已经测过响度时直接开第二遍（3b 的播放估计值也走这里）。
    pub fn with_measured(
        plan: &'a ChapterPlan,
        segments: &'a [Segment<S>],
        measured_lufs: f64,
    ) -> Self {
        let gain_db = chapter_gain_db(measured_lufs);
        Self {
            pre: PreMasterStream::new(plan, segments),
            limiter: Limiter::new(plan.sample_rate),
            gain: db_to_linear(gain_db) as f32,
            gain_db,
            measured_lufs,
            ready: VecDeque::new(),
            flushed: false,
        }
    }

    pub fn gain_db(&self) -> f64 {
        self.gain_db
    }

    pub fn measured_lufs(&self) -> f64 {
        self.measured_lufs
    }

    /// 拉最多 `max_samples` 个母带后样本；章结束返回 `None`。
    pub fn next_block(&mut self, max_samples: usize) -> Result<Option<Vec<f32>>, DspError> {
        let max_samples = max_samples.max(1);
        while self.ready.len() < max_samples && !self.flushed {
            match self.pre.next_block(max_samples)? {
                Some(mut block) => {
                    block.iter_mut().for_each(|v| *v *= self.gain);
                    self.ready.extend(self.limiter.process(&block));
                }
                None => {
                    self.flushed = true;
                    self.ready.extend(self.limiter.flush());
                }
            }
        }
        let n = self.ready.len().min(max_samples);
        Ok((n > 0).then(|| self.ready.drain(..n).collect()))
    }
}
