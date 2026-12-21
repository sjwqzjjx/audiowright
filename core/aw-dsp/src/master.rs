// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章节母带：第一遍测整章积分响度，第二遍乘章增益（拉到 -18 LUFS，夹 ±10 dB）再过限幅器。

use std::collections::VecDeque;
use std::sync::Arc;

use crate::DspError;
use crate::held::Held;
use crate::limiter::Limiter;
use crate::loudness::db_to_linear;
use crate::plan::{ChapterPlan, Segment};
use crate::preset::{ChapterLevels, LoudnessPreset, MasterSpec};
use crate::render::FADE_MS;
use crate::render::{PreMasterStream, measure_chapter};
use crate::source::SegmentSource;
use crate::trim::ms_to_samples;

pub const CHAPTER_TARGET_LUFS: f64 = -18.0;
pub const CHAPTER_GAIN_LIMIT_DB: f64 = 10.0;

/// 标准预设的章增益（dB）。整章静音（负无穷）或测不出时为 0。
pub fn chapter_gain_db(measured_lufs: f64) -> f64 {
    LoudnessPreset::Standard.spec().gain_db(ChapterLevels {
        lufs: measured_lufs,
        rms_db: f64::NAN,
    })
}

/// 第二遍：母带后的样本流。
pub struct MasteredStream<'a, S> {
    pre: PreMasterStream<'a, S>,
    /// None：只乘增益、不限幅（换输出采样率时在输出采样率上另做限幅）。
    limiter: Option<Limiter>,
    /// 章采样率。
    sample_rate: u32,
    gain: f32,
    gain_db: f64,
    measured_lufs: f64,
    ready: VecDeque<f32>,
    flushed: bool,
    /// 已输出 + 已跳过的样本数。
    position: u64,
    /// 跳到句子中间起播时的线性淡入：总长与已淡入的样本数（0 表示不淡入）。
    fade_len: usize,
    fade_done: usize,
}

/// 先流式测一遍整章响度，再返回第二遍的流。
pub fn master_chapter<'a, S: SegmentSource>(
    plan: &'a ChapterPlan,
    segments: &'a [Segment<S>],
) -> Result<MasteredStream<'a, S>, DspError> {
    let measured = measure_chapter(plan, segments)?;
    Ok(MasteredStream::with_measured(plan, segments, measured))
}

impl<S: SegmentSource + 'static> MasteredStream<'static, S> {
    /// 持有计划和句子的流，可以放进长期存在的对象（播放拉流）。
    pub fn owned(plan: Arc<ChapterPlan>, segments: Arc<[Segment<S>]>, measured_lufs: f64) -> Self {
        Self::owned_with_preset(
            plan,
            segments,
            lufs_only(measured_lufs),
            LoudnessPreset::Standard,
        )
    }

    /// 同 [`Self::owned`]，按指定预设做母带。
    pub fn owned_with_preset(
        plan: Arc<ChapterPlan>,
        segments: Arc<[Segment<S>]>,
        levels: ChapterLevels,
        preset: LoudnessPreset,
    ) -> Self {
        Self::from_held(Held::Shared(plan), Held::Shared(segments), levels, preset)
    }

    /// 同 [`Self::owned`]，按指定母带规格。
    pub fn owned_with_spec(
        plan: Arc<ChapterPlan>,
        segments: Arc<[Segment<S>]>,
        levels: ChapterLevels,
        spec: MasterSpec,
    ) -> Self {
        Self::from_spec(Held::Shared(plan), Held::Shared(segments), levels, spec)
    }
}

/// 只有积分响度（标准预设只用它）。
fn lufs_only(lufs: f64) -> ChapterLevels {
    ChapterLevels {
        lufs,
        rms_db: f64::NAN,
    }
}

impl<'a, S: SegmentSource> MasteredStream<'a, S> {
    /// 已经测过响度时直接开第二遍（3b 的播放估计值也走这里）。
    pub fn with_measured(
        plan: &'a ChapterPlan,
        segments: &'a [Segment<S>],
        measured_lufs: f64,
    ) -> Self {
        Self::with_preset(
            plan,
            segments,
            lufs_only(measured_lufs),
            LoudnessPreset::Standard,
        )
    }

    /// 已经测过（[`crate::measure_chapter_levels`]）时，按指定预设开第二遍。
    pub fn with_preset(
        plan: &'a ChapterPlan,
        segments: &'a [Segment<S>],
        levels: ChapterLevels,
        preset: LoudnessPreset,
    ) -> Self {
        Self::from_held(
            Held::Borrowed(plan),
            Held::Borrowed(segments),
            levels,
            preset,
        )
    }

    /// 按一份母带规格开第二遍（导出时用：预设的规格再加上编码余量）。
    pub fn with_spec(
        plan: &'a ChapterPlan,
        segments: &'a [Segment<S>],
        levels: ChapterLevels,
        spec: MasterSpec,
    ) -> Self {
        Self::from_spec(Held::Borrowed(plan), Held::Borrowed(segments), levels, spec)
    }

    fn from_held(
        plan: Held<'a, ChapterPlan>,
        segments: Held<'a, [Segment<S>]>,
        levels: ChapterLevels,
        preset: LoudnessPreset,
    ) -> Self {
        Self::from_spec(plan, segments, levels, preset.spec())
    }

    fn from_spec(
        plan: Held<'a, ChapterPlan>,
        segments: Held<'a, [Segment<S>]>,
        levels: ChapterLevels,
        spec: MasterSpec,
    ) -> Self {
        let gain_db = spec.gain_db(levels);
        let sample_rate = plan.sample_rate;
        Self {
            pre: PreMasterStream::from_held(plan, segments),
            limiter: Some(Limiter::with_ceiling(
                sample_rate,
                spec.ceiling_db,
                spec.true_peak,
            )),
            sample_rate,
            gain: db_to_linear(gain_db) as f32,
            gain_db,
            measured_lufs: levels.lufs,
            ready: VecDeque::new(),
            flushed: false,
            position: 0,
            fade_len: 0,
            fade_done: 0,
        }
    }

    /// 去掉限幅器，只乘章增益（导出换输出采样率时用：重采样后在输出采样率上再限幅）。
    #[must_use]
    pub fn without_limiter(mut self) -> Self {
        self.limiter = None;
        self
    }

    /// 章采样率。
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// 已输出 + 已跳过的样本数。
    pub fn position(&self) -> u64 {
        self.position
    }

    /// 从 `sample` 开始输出（只能在还没输出任何样本时调用，否则报错）。整句都在前面的句子不读文件；
    /// 限幅器从初始状态开始，所以在停顿中间起步时与连续输出逐位相同。落在句子中间时，输出的
    /// 前 [`FADE_MS`](crate::FADE_MS) 毫秒线性淡入（第一个样本是 0），避免从波形中间切入的爆音。
    /// 超过章长时直接到章尾。
    pub fn skip_to(&mut self, sample: u64) -> Result<(), DspError> {
        if self.position != 0 || self.flushed || !self.ready.is_empty() {
            return Err(DspError::Loudness("skip_to 只能在开始输出之前调用".into()));
        }
        self.position = self.pre.skip(sample)?;
        if self.pre.mid_audio() {
            self.fade_len = ms_to_samples(FADE_MS, self.sample_rate).max(1);
            self.fade_done = 0;
        }
        Ok(())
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
                    match self.limiter.as_mut() {
                        Some(l) => self.ready.extend(l.process(&block)),
                        None => self.ready.extend(block),
                    }
                }
                None => {
                    self.flushed = true;
                    if let Some(l) = self.limiter.as_mut() {
                        self.ready.extend(l.flush());
                    }
                }
            }
        }
        let n = self.ready.len().min(max_samples);
        self.position += n as u64;
        let mut out: Vec<f32> = self.ready.drain(..n).collect();
        self.fade_in(&mut out);
        Ok((n > 0).then_some(out))
    }

    fn fade_in(&mut self, out: &mut [f32]) {
        for v in out.iter_mut() {
            if self.fade_done >= self.fade_len {
                return;
            }
            *v *= self.fade_done as f32 / self.fade_len as f32;
            self.fade_done += 1;
        }
    }
}
