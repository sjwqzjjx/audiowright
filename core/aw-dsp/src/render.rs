// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 照章计划流式出“母带前”的样本：停顿 → 句子（裁剪、句增益、淡入淡出）→ … → 章尾停顿。
//! 内存里只有当前一句和一个输出块。

use std::sync::Arc;

use crate::DspError;
use crate::held::Held;
use crate::loudness::{db_to_linear, loudness_err, meter};
use crate::plan::{ChapterPlan, PlanItem, Segment, load_segment};
use crate::preset::ChapterLevels;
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

impl<S: SegmentSource + 'static> PreMasterStream<'static, S> {
    /// 播放和导出共用不可变计划，跳转时只重新建立游标。
    pub fn owned(plan: Arc<ChapterPlan>, segments: Arc<[Segment<S>]>) -> Self {
        Self::from_held(Held::Shared(plan), Held::Shared(segments))
    }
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

    /// 当前停在一句音频的中间（跳转落在句子里，接下来输出的不是句首）。
    pub(crate) fn mid_audio(&self) -> bool {
        matches!(&self.piece, Piece::Audio { samples, pos } if *pos > 0 && *pos < samples.len())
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
        // 累计换算与单句四舍五入至多差一帧，在句尾淡出区补齐或截短。
        audio.resize(item.audio_len as usize, 0.0);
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
    Ok(measure_chapter_levels_cancellable(plan, segments, stop)?.lufs)
}

/// 第一遍：一次流式走完整章，同时测积分响度和 RMS（所有响度预设通用）。
pub fn measure_chapter_levels<S: SegmentSource>(
    plan: &ChapterPlan,
    segments: &[Segment<S>],
) -> Result<ChapterLevels, DspError> {
    measure_chapter_levels_cancellable(plan, segments, &|| false)
}

/// 同 [`measure_chapter_levels`]，可取消。
pub fn measure_chapter_levels_cancellable<S: SegmentSource>(
    plan: &ChapterPlan,
    segments: &[Segment<S>],
    stop: &dyn Fn() -> bool,
) -> Result<ChapterLevels, DspError> {
    let mut m = meter(plan.sample_rate)?;
    let mut sum_sq = 0f64;
    let mut count = 0u64;
    let mut stream = PreMasterStream::new(plan, segments);
    loop {
        if stop() {
            return Err(DspError::Cancelled);
        }
        let Some(block) = stream.next_block(MEASURE_BLOCK)? else {
            break;
        };
        m.add_frames_f32(&block).map_err(loudness_err)?;
        sum_sq += block
            .iter()
            .map(|&v| f64::from(v) * f64::from(v))
            .sum::<f64>();
        count += block.len() as u64;
    }
    let rms_db = if count == 0 || sum_sq == 0.0 {
        f64::NEG_INFINITY
    } else {
        10.0 * (sum_sq / count as f64).log10()
    };
    Ok(ChapterLevels {
        lufs: m.loudness_global().map_err(loudness_err)?,
        rms_db,
    })
}

/// 增量整章响度计：按章内样本位置往后喂，已经喂过的部分不再读。
/// 边渲染边播放时，前缀每延长一次只读新增的句子。
pub struct ChapterMeter {
    meter: ebur128::EbuR128,
    sample_rate: u32,
    fed: u64,
}

impl ChapterMeter {
    pub fn new(sample_rate: u32) -> Result<Self, DspError> {
        Ok(Self {
            meter: meter(sample_rate)?,
            sample_rate,
            fed: 0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// 已经喂到的章内样本位置。
    pub fn fed(&self) -> u64 {
        self.fed
    }

    /// 计划变了以后，已喂部分在新计划里的位置（调用方按句子重新对齐后设置）。
    pub fn set_fed(&mut self, fed: u64) {
        self.fed = fed;
    }

    /// 把 `[fed, to)` 的母带前样本喂进去（`to` 不超过章长）。整句都在 `fed` 之前的句子不读。
    pub fn feed_to<S: SegmentSource>(
        &mut self,
        plan: &ChapterPlan,
        segments: &[Segment<S>],
        to: u64,
    ) -> Result<(), DspError> {
        if to <= self.fed {
            return Ok(());
        }
        let mut stream = PreMasterStream::new(plan, segments);
        let start = stream.skip(self.fed)?;
        let mut left = to - start;
        while left > 0 {
            let want = left.min(MEASURE_BLOCK as u64) as usize;
            let Some(block) = stream.next_block(want)? else {
                break;
            };
            self.meter.add_frames_f32(&block).map_err(loudness_err)?;
            left -= block.len() as u64;
        }
        self.fed = to - left;
        Ok(())
    }

    /// 到目前为止的积分响度（LUFS）。
    pub fn lufs(&self) -> Result<f64, DspError> {
        self.meter.loudness_global().map_err(loudness_err)
    }
}
