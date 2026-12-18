// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 照章计划流式出“母带前”的样本：停顿 → 句子（裁剪、句增益、淡入淡出）→ … → 章尾停顿。
//! 内存里只有当前一句和一个输出块。

use crate::DspError;
use crate::held::Held;
use crate::loudness::{db_to_linear, loudness_err, meter};
use crate::plan::{ChapterPlan, PlanItem, Segment, load_segment};
use crate::source::SegmentSource;
use crate::trim::ms_to_samples;

/// 每句首尾的线性淡入淡出时长。
pub const FADE_MS: u32 = 10;
/// 测整章响度时每次拉的块大小（样本）。
const MEASURE_BLOCK: usize = 48_000;

/// 首尾线性淡入淡出；淡长度不超过句长一半。第一个和最后一个样本都是 0。
pub(crate) fn apply_fades(samples: &mut [f32], sample_rate: u32) {
    let fade = ms_to_samples(FADE_MS, sample_rate).min(samples.len() / 2);
    let n = samples.len();
    for i in 0..fade {
        let g = i as f32 / fade as f32;
        samples[i] *= g;
        samples[n - 1 - i] *= g;
    }
}

/// 当前正在输出的片段。
enum Piece {
    Silence(u64),
    Audio { samples: Vec<f32>, pos: usize },
    Done,
}

pub struct PreMasterStream<'a, S> {
    plan: Held<'a, ChapterPlan>,
    segments: Held<'a, [Segment<S>]>,
    /// 下一个要展开的计划项；等于 items.len() 时轮到章尾停顿。
    next_item: usize,
    /// 当前项的停顿是否已经输出（接下来该输出音频）。
    audio_pending: bool,
    piece: Piece,
    emitted: u64,
}

impl<'a, S: SegmentSource> PreMasterStream<'a, S> {
    pub fn new(plan: &'a ChapterPlan, segments: &'a [Segment<S>]) -> Self {
        Self::from_held(Held::Borrowed(plan), Held::Borrowed(segments))
    }

    pub(crate) fn from_held(plan: Held<'a, ChapterPlan>, segments: Held<'a, [Segment<S>]>) -> Self {
        Self {
            plan,
            segments,
            next_item: 0,
            audio_pending: false,
            piece: Piece::Silence(0),
            emitted: 0,
        }
    }

    /// 已输出的样本数。
    pub fn position(&self) -> u64 {
        self.emitted
    }

    /// 跳过 `n` 个样本（不输出），返回实际跳过的数目（章尾不足时更少）。
    /// 整句都落在跳过范围里的句子不读文件。
    pub fn skip(&mut self, mut n: u64) -> Result<u64, DspError> {
        let start = self.emitted;
        while n > 0 {
            match &mut self.piece {
                Piece::Done => break,
                Piece::Silence(left) if *left > 0 => {
                    let k = (*left).min(n);
                    *left -= k;
                    n -= k;
                    self.emitted += k;
                }
                Piece::Audio { samples, pos } if *pos < samples.len() => {
                    let k = ((samples.len() - *pos) as u64).min(n);
                    *pos += k as usize;
                    n -= k;
                    self.emitted += k;
                }
                _ => {
                    let whole = self
                        .audio_pending
                        .then(|| self.plan.items[self.next_item].audio_len)
                        .filter(|&len| len <= n);
                    if let Some(len) = whole {
                        self.audio_pending = false;
                        self.next_item += 1;
                        self.piece = Piece::Silence(0);
                        n -= len;
                        self.emitted += len;
                    } else {
                        self.piece = self.advance()?;
                    }
                }
            }
        }
        Ok(self.emitted - start)
    }

    /// 拉最多 `max_samples` 个样本；章结束返回 `None`。
    pub fn next_block(&mut self, max_samples: usize) -> Result<Option<Vec<f32>>, DspError> {
        let max_samples = max_samples.max(1);
        let mut out = Vec::with_capacity(max_samples.min(1 << 20));
        while out.len() < max_samples {
            match &mut self.piece {
                Piece::Done => break,
                Piece::Silence(left) if *left > 0 => {
                    let n = (*left).min((max_samples - out.len()) as u64);
                    out.resize(out.len() + n as usize, 0.0);
                    *left -= n;
                }
                Piece::Audio { samples, pos } if *pos < samples.len() => {
                    let n = (samples.len() - *pos).min(max_samples - out.len());
                    out.extend_from_slice(&samples[*pos..*pos + n]);
                    *pos += n;
                }
                _ => self.piece = self.advance()?,
            }
        }
        self.emitted += out.len() as u64;
        Ok((!out.is_empty()).then_some(out))
    }

    /// 当前片段用完，换下一个：停顿 → 音频 → 下一项的停顿 … → 章尾停顿 → 结束。
    fn advance(&mut self) -> Result<Piece, DspError> {
        if self.audio_pending {
            self.audio_pending = false;
            let index = self.next_item;
            self.next_item += 1;
            return Ok(Piece::Audio {
                samples: self.render_item(index)?,
                pos: 0,
            });
        }
        match self.plan.items.get(self.next_item) {
            Some(item) => {
                self.audio_pending = true;
                Ok(Piece::Silence(item.lead_silence))
            }
            None if self.next_item == self.plan.items.len() => {
                self.next_item += 1;
                Ok(Piece::Silence(self.plan.tail_silence))
            }
            None => Ok(Piece::Done),
        }
    }

    /// 读出一句，按计划裁剪、乘句增益、淡入淡出。
    /// 先核对长度和指纹：和做计划时读到的不一样就报 `SourceChanged`，不拿旧计划套新音频。
    fn render_item(&self, index: usize) -> Result<Vec<f32>, DspError> {
        let item: &PlanItem = &self.plan.items[index];
        let seg = &self.segments[item.segment_index];
        let src = seg.source.as_ref().ok_or_else(|| DspError::NotReady {
            ids: vec![seg.id],
            total: 1,
        })?;
        let (loaded, source_len) =
            load_segment(src, self.plan.sample_rate).map_err(|e| e.in_segment(seg.id))?;
        let changed = DspError::SourceChanged { segment_id: seg.id };
        if source_len != item.audio.source_len
            || loaded.fingerprint != item.audio.source_fingerprint
        {
            return Err(changed);
        }
        if item.audio.empty {
            return Ok(vec![0.0; item.audio_len as usize]);
        }
        let mut audio = loaded
            .samples
            .get(item.audio.trim.clone())
            .ok_or(changed)?
            .to_vec();
        let gain = db_to_linear(item.audio.gain_db) as f32;
        audio.iter_mut().for_each(|v| *v *= gain);
        apply_fades(&mut audio, self.plan.sample_rate);
        Ok(audio)
    }
}

/// 第一遍：流式走完整章，只测积分响度（LUFS）。整章静音时为负无穷。
pub fn measure_chapter<S: SegmentSource>(
    plan: &ChapterPlan,
    segments: &[Segment<S>],
) -> Result<f64, DspError> {
    measure_chapter_cancellable(plan, segments, &|| false)
}

/// 同 [`measure_chapter`]，每块之前问一次 `stop`，返回 true 时报 [`DspError::Cancelled`]。
pub fn measure_chapter_cancellable<S: SegmentSource>(
    plan: &ChapterPlan,
    segments: &[Segment<S>],
    stop: &dyn Fn() -> bool,
) -> Result<f64, DspError> {
    let mut m = meter(plan.sample_rate)?;
    let mut stream = PreMasterStream::new(plan, segments);
    loop {
        if stop() {
            return Err(DspError::Cancelled);
        }
        let Some(block) = stream.next_block(MEASURE_BLOCK)? else {
            break;
        };
        m.add_frames_f32(&block).map_err(loudness_err)?;
    }
    m.loudness_global().map_err(loudness_err)
}
