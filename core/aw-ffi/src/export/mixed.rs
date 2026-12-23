// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放和导出的 48 kHz 工程总线。第一遍测整章，第二遍增益、转采样、联动限幅。
//! 标准响度以纯人声为准（见 `Planned::basis`），ACX 和播客按交付声道测整份混音。
//! 内部位置和块长均为帧，只有交错缓冲区的下标才乘声道数。

use std::collections::VecDeque;
use std::sync::Arc;

use aw_dsp::{
    BusMeter, ChapterLevels, ChapterPlan, DspError, Limiter, MasterSpec, PROJECT_RATE,
    PreMasterStream, Segment, SincResampler, StereoLimiter, WavSource,
};

use crate::assemble::Planned;
use crate::mix::{MixBus, Seam};

const BLOCK: usize = 4096;
/// 覆盖 50 ms 释放、两段 5 ms 前瞻窗口与过采样滤波历史。
const PREROLL: u64 = PROJECT_RATE as u64 / 10;
type Voice = PreMasterStream<'static, WavSource>;

struct Source {
    plan: Arc<ChapterPlan>,
    segments: Arc<[Segment<WavSource>]>,
    bus: Option<Arc<MixBus>>,
    seam: Option<Seam>,
    limit: u64,
    channels: usize,
}

impl Source {
    fn new(p: &Planned, channels: u32) -> Self {
        Self {
            plan: p.plan.clone(),
            segments: p.segments.clone(),
            bus: p.mix.clone(),
            seam: None,
            limit: p.limit,
            channels: channels as usize,
        }
    }

    fn voice(&self) -> Voice {
        Voice::owned(self.plan.clone(), self.segments.clone())
    }

    fn read(&self, voice: &mut Voice) -> Result<Option<Vec<f32>>, DspError> {
        let start = voice.position();
        if start >= self.limit {
            return Ok(None);
        }
        let n = (self.limit - start).min(BLOCK as u64) as usize;
        let mono = voice
            .next_block(n)?
            .filter(|x| x.len() == n)
            .ok_or_else(|| DspError::Wav("工程音频提前结束".into()))?;
        let block = match (&self.bus, self.channels) {
            (Some(bus), 2) => bus.render(start, &mono, self.seam.as_ref())?,
            (Some(bus), _) => bus
                .render(start, &mono, None)?
                .chunks_exact(2)
                .map(|p| (p[0] + p[1]) * 0.5)
                .collect(),
            (None, 2) => mono.into_iter().flat_map(|x| [x, x]).collect(),
            (None, _) => mono,
        };
        Ok(Some(block))
    }

    fn measure(&self, stop: &dyn Fn() -> bool) -> Result<ChapterLevels, DspError> {
        let mut voice = self.voice();
        let mut meter = BusMeter::levels_only(PROJECT_RATE, self.channels as u32)?;
        loop {
            if stop() {
                return Err(DspError::Cancelled);
            }
            let Some(pcm) = self.read(&mut voice)? else {
                break;
            };
            meter.feed(&pcm)?;
        }
        meter.levels()
    }
}

fn playback_gain_db(lufs: f64) -> f64 {
    aw_dsp::LoudnessPreset::Standard
        .spec()
        .gain_db(ChapterLevels {
            lufs,
            rms_db: f64::NAN,
        })
}

enum Peak {
    Mono(Box<Limiter>),
    Stereo(Box<StereoLimiter>),
}

impl Peak {
    fn new(rate: u32, channels: usize, ceiling: f64) -> Self {
        if channels == 2 {
            Self::Stereo(Box::new(StereoLimiter::new(rate, ceiling)))
        } else {
            Self::Mono(Box::new(Limiter::with_ceiling(rate, ceiling, true)))
        }
    }

    fn process(&mut self, block: &[f32]) -> Result<Vec<f32>, DspError> {
        match self {
            Self::Mono(l) => Ok(l.process(block)),
            Self::Stereo(l) => l.process(block),
        }
    }

    fn flush(&mut self) -> Vec<f32> {
        match self {
            Self::Mono(l) => l.flush(),
            Self::Stereo(l) => l.flush(),
        }
    }
}

/// 播放中估计的响度更新后，增益每秒最多移动这么多，听不出台阶。
const RAMP_DB_PER_SECOND: f64 = 3.0;

/// 章增益。目标不变时是常数，与导出逐位一致。
#[derive(Clone, Copy)]
struct Gain {
    now: f64,
    target: f64,
}

impl Gain {
    fn fixed(db: f64) -> Self {
        let gain = 10f64.powf(db / 20.);
        Self {
            now: gain,
            target: gain,
        }
    }

    fn apply(&mut self, block: &mut [f32], channels: usize) {
        if self.now == self.target {
            let gain = self.now as f32;
            block.iter_mut().for_each(|x| *x *= gain);
            return;
        }
        let step = 10f64.powf(RAMP_DB_PER_SECOND / 20. / f64::from(PROJECT_RATE));
        for frame in block.chunks_exact_mut(channels) {
            self.now = if self.now < self.target {
                (self.now * step).min(self.target)
            } else {
                (self.now / step).max(self.target)
            };
            frame.iter_mut().for_each(|x| *x *= self.now as f32);
        }
    }
}

pub(crate) struct MixedMaster {
    source: Source,
    voice: Voice,
    gain: Gain,
    ceiling: f64,
    resamplers: Vec<SincResampler>,
    peak: Peak,
    remaining: u64,
    flushed: bool,
    ready: VecDeque<f32>,
}

impl MixedMaster {
    /// 试听。`lufs` 是纯人声的积分响度（见 [`Planned::basis`]），可以先给估计值，
    /// 之后用 [`Self::set_loudness`] 平滑收敛。`previous` 是前缀变长前的流和接缝，增益与音轨从它接着走。
    pub(crate) fn playback(
        p: &Planned,
        position: u64,
        lufs: f64,
        previous: Option<(&Self, Seam)>,
    ) -> Result<Self, DspError> {
        let mut source = Source::new(p, 2);
        if source.bus.is_none() {
            return Err(DspError::Wav("缺少混音总线".into()));
        }
        let mut current = Gain::fixed(playback_gain_db(lufs));
        if let Some((old, seam)) = previous {
            source.seam = Some(seam);
            current.now = old.gain.now;
        }
        let mut stream = Self::with_gain(
            source,
            // 预热限幅器时保持接缝前的增益，之后才开始移动。
            Gain {
                target: current.now,
                ..current
            },
            aw_dsp::LoudnessPreset::Standard.spec(),
            PROJECT_RATE,
            p.limit,
        )?;
        if position > 0 {
            stream.seek(position)?;
        }
        stream.gain = current;
        Ok(stream)
    }

    /// 更新响度测量值，增益从当前值平滑移到新目标。
    pub(crate) fn set_loudness(&mut self, lufs: f64) {
        self.gain.target = Gain::fixed(playback_gain_db(lufs)).target;
    }

    pub(super) fn measure(
        p: &Planned,
        channels: u32,
        stop: &dyn Fn() -> bool,
    ) -> Result<ChapterLevels, DspError> {
        Source::new(p, channels).measure(stop)
    }

    pub(super) fn export(
        p: &Planned,
        channels: u32,
        levels: ChapterLevels,
        spec: MasterSpec,
        rate: u32,
        target: u64,
    ) -> Result<Self, DspError> {
        Self::new(Source::new(p, channels), levels, spec, rate, target)
    }

    fn new(
        source: Source,
        levels: ChapterLevels,
        spec: MasterSpec,
        rate: u32,
        target: u64,
    ) -> Result<Self, DspError> {
        let gain = Gain::fixed(spec.gain_db(levels));
        Self::with_gain(source, gain, spec, rate, target)
    }

    fn with_gain(
        source: Source,
        gain: Gain,
        spec: MasterSpec,
        rate: u32,
        target: u64,
    ) -> Result<Self, DspError> {
        let mut resamplers = Vec::new();
        if rate != PROJECT_RATE {
            for _ in 0..source.channels {
                resamplers.push(SincResampler::new(PROJECT_RATE, rate)?);
            }
        }
        Ok(Self {
            voice: source.voice(),
            peak: Peak::new(rate, source.channels, spec.ceiling_db),
            source,
            gain,
            ceiling: spec.ceiling_db,
            resamplers,
            remaining: target,
            flushed: false,
            ready: VecDeque::new(),
        })
    }

    /// 只用于原速工程帧播放。复用第一遍结果，从目标前一小段恢复限幅器状态。
    pub(crate) fn seek(&mut self, position: u64) -> Result<(), DspError> {
        debug_assert!(self.resamplers.is_empty());
        let target = position.min(self.source.limit);
        let begin = target.saturating_sub(PREROLL);
        self.voice = self.source.voice();
        self.voice.skip(begin)?;
        self.peak = Peak::new(PROJECT_RATE, self.source.channels, self.ceiling);
        self.remaining = self.source.limit - begin;
        self.ready.clear();
        self.flushed = false;
        if target > begin {
            // 跳转后直接用目标增益，预热段也一样。
            self.gain.now = self.gain.target;
            self.next_block((target - begin) as usize)?;
        }
        Ok(())
    }

    /// 只有转采样时才拆声道。两路使用同一输入帧数、相位和冲尾时机。
    fn convert(&mut self, pcm: Option<Vec<f32>>) -> Result<Vec<f32>, DspError> {
        if self.resamplers.is_empty() {
            return pcm.ok_or_else(|| DspError::Resample("混音帧数不足".into()));
        }
        let channels = self.source.channels;
        let mut planes = Vec::with_capacity(channels);
        for (ch, resampler) in self.resamplers.iter_mut().enumerate() {
            planes.push(match &pcm {
                Some(block) if channels == 1 => resampler.process(block)?,
                Some(block) => {
                    let samples = block
                        .iter()
                        .skip(ch)
                        .step_by(channels)
                        .copied()
                        .collect::<Vec<_>>();
                    resampler.process(&samples)?
                }
                None => resampler.flush()?,
            });
        }
        if channels == 1 {
            return Ok(planes.remove(0));
        }
        let [left, right] = planes.as_slice() else {
            unreachable!()
        };
        debug_assert_eq!(left.len(), right.len());
        Ok(left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect())
    }

    pub(crate) fn next_block(&mut self, max_frames: usize) -> Result<Option<Vec<f32>>, DspError> {
        let channels = self.source.channels;
        let wanted = max_frames.max(1).saturating_mul(channels);
        while self.ready.len() < wanted && !self.flushed {
            if self.remaining == 0 {
                self.ready.extend(self.peak.flush());
                self.flushed = true;
                break;
            }
            let mut input = self.source.read(&mut self.voice)?;
            if let Some(block) = &mut input {
                self.gain.apply(block, channels);
            }
            let pcm = self.convert(input)?;
            let frames = self.remaining.min((pcm.len() / channels) as u64);
            self.remaining -= frames;
            self.ready
                .extend(self.peak.process(&pcm[..frames as usize * channels])?);
        }
        let n = self.ready.len().min(wanted);
        Ok((n > 0).then(|| self.ready.drain(..n).collect()))
    }
}
