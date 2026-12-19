// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出：把 AAC 帧封装成带章节、元数据和封面的 M4B。
//!
//! 文件布局：`ftyp` → `moov`（放在前面，播放器打开快）→ `mdat`（先是章节标题样本，再是音频帧）。

mod chapters;
mod cue;
mod mp4;
mod writer;

use std::path::Path;

use chapters::{ChapterSpan, MAX_CHAPTERS};
use mp4::{AudioTrack, MOVIE_TIMESCALE, SAMPLES_PER_AAC_FRAME, container};
use writer::MDAT_HEADER_LEN;

pub use cue::format_cue;
pub use writer::{FileKind, M4bWriter};

const CHAPTER_TRACK_ID: u32 = 2;

/// 一个文件里音频数据的上限（字节）：`mdat`、`stco` 用 32 位偏移，超过就写不了。
pub const MAX_AUDIO_BYTES: u64 = u32::MAX as u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub title: String,
    pub start_ms: u64,
}

/// AAC 前导与有效样本数（每声道）：写 `elst` 和 `iTunSMPB`，让播放器跳过前导、去掉尾部补齐。
/// 前导数由编码器给出（Swift `AacEncoder.primingSamples`），有效样本数是喂给编码器的 PCM 帧数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gapless {
    pub priming_samples: u32,
    pub valid_samples: u64,
}

/// 写进 `udta/meta/ilst` 的元数据。空字符串的可选项不写（书名、作者总是写，与 M1 一致）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct M4bMeta {
    /// ©nam 与 ©alb。
    pub title: String,
    /// ©ART。
    pub author: String,
    /// 朗读者，写 ©wrt（Apple 图书把它显示为朗读者 / 作曲者）。
    pub narrator: String,
    /// ©day。
    pub year: String,
    /// ©gen。
    pub genre: String,
    /// 简介：desc 写前 255 字节以内（按字符边界截断），ldes 写全文。
    pub description: String,
    /// 封面（JPEG 或 PNG，按文件头判断；其他格式不写）。
    pub cover: Option<Vec<u8>>,
}

/// 封面图片格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverFormat {
    Jpeg,
    Png,
}

const PNG_MAGIC: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG_MAGIC: &[u8] = &[0xFF, 0xD8, 0xFF];

/// 按文件头判断封面格式；不是 JPEG / PNG 时为 None。
pub fn cover_format(bytes: &[u8]) -> Option<CoverFormat> {
    if bytes.starts_with(JPEG_MAGIC) {
        Some(CoverFormat::Jpeg)
    } else if bytes.starts_with(PNG_MAGIC) {
        Some(CoverFormat::Png)
    } else {
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("写文件失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("没有音频帧")]
    EmptyAudio,
    #[error("第 {index} 章的起点超出了音频总时长")]
    ChapterOutOfRange { index: usize },
    #[error("章节起点必须严格递增")]
    ChaptersNotSorted,
    #[error("第一章必须从 0 毫秒开始")]
    FirstChapterNotAtZero,
    #[error("章节太多：{count} 章，最多 255 章；请改用每卷一个文件")]
    TooManyChapters { count: usize },
    #[error("文件太大：超过 4 GB")]
    TooLarge,
    #[error("M4A（每章一个文件）不能带章节")]
    ChaptersInM4a,
    #[error(
        "无缝播放信息不对：前导 {priming_samples} + 有效样本 {valid_samples} \
         须大于 0 且不超过已编码的 {encoded_samples} 个样本"
    )]
    InvalidGapless {
        priming_samples: u32,
        valid_samples: u64,
        encoded_samples: u64,
    },
    #[error("不支持的音频格式：{sample_rate} Hz，{channels} 声道")]
    UnsupportedFormat { sample_rate: u32, channels: u8 },
}

/// MPEG-4 标准采样率表，下标就是 AudioSpecificConfig 里的 samplingFrequencyIndex。
const AAC_SAMPLE_RATES: [u32; 12] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
];
const AAC_LC_OBJECT_TYPE: u8 = 2;

/// AAC-LC 的 2 字节 AudioSpecificConfig：5 位对象类型、4 位采样率下标、4 位声道数、3 位 0。
pub fn aac_lc_config(sample_rate: u32, channels: u8) -> Result<[u8; 2], ExportError> {
    let unsupported = || ExportError::UnsupportedFormat {
        sample_rate,
        channels,
    };
    let index = AAC_SAMPLE_RATES
        .iter()
        .position(|&r| r == sample_rate)
        .ok_or_else(unsupported)?;
    if !(1..=7).contains(&channels) {
        return Err(unsupported());
    }
    let bits =
        (u16::from(AAC_LC_OBJECT_TYPE) << 11) | ((index as u16) << 7) | (u16::from(channels) << 3);
    Ok(bits.to_be_bytes())
}

/// 写出 M4B。`aac_frames` 是一帧一个元素的原始 AAC（每帧 1024 个采样，不带 ADTS 头）。
/// 一次性版本，内部就是 [`M4bWriter`]：先写临时文件，成功后再改名，失败不留残缺文件。
pub fn write_m4b(
    out: &Path,
    aac_frames: &[Vec<u8>],
    audio_specific_config: [u8; 2],
    sample_rate: u32,
    chapters: &[Chapter],
    meta: &M4bMeta,
) -> Result<(), ExportError> {
    let mut writer = M4bWriter::create(out, sample_rate, audio_specific_config)?;
    writer.push_frames(aac_frames)?;
    writer.finish(chapters, meta)
}

/// 有前导信息时的展示时长：有效样本数换算成毫秒（四舍五入）。
/// 同时校验前导 + 有效样本不超过已编码的样本，前导能放进 elst 的有符号 32 位 media_time。
fn gapless_duration_ms(g: Gapless, frames: u64, sample_rate: u32) -> Result<u32, ExportError> {
    let encoded_samples = frames * u64::from(SAMPLES_PER_AAC_FRAME);
    let fits = g.valid_samples > 0
        && i32::try_from(g.priming_samples).is_ok()
        && u64::from(g.priming_samples) + g.valid_samples <= encoded_samples;
    if !fits {
        return Err(ExportError::InvalidGapless {
            priming_samples: g.priming_samples,
            valid_samples: g.valid_samples,
            encoded_samples,
        });
    }
    let rate = u64::from(sample_rate);
    let ms = (g.valid_samples * u64::from(MOVIE_TIMESCALE) + rate / 2) / rate;
    u32::try_from(ms).map_err(|_| ExportError::TooLarge)
}

/// iTunSMPB 的值；尾部补齐 = 已编码样本 − 前导 − 有效样本（已由 `gapless_duration_ms` 校验）。
fn gapless_smpb(g: Gapless, frames: u64) -> String {
    let encoded = frames * u64::from(SAMPLES_PER_AAC_FRAME);
    let padding = encoded - u64::from(g.priming_samples) - g.valid_samples;
    mp4::itun_smpb(
        g.priming_samples,
        u32::try_from(padding).unwrap_or(u32::MAX),
        g.valid_samples,
    )
}

fn audio_duration_ms(frames: u64, sample_rate: u32) -> Result<u32, ExportError> {
    let samples = frames * u64::from(SAMPLES_PER_AAC_FRAME);
    let ms = samples * u64::from(MOVIE_TIMESCALE) / u64::from(sample_rate);
    u32::try_from(ms).map_err(|_| ExportError::TooLarge)
}

/// 校验章节并算出每章时长。没有章节时返回空列表（不写章节轨和 chpl）。
fn chapter_spans(chapters: &[Chapter], total_ms: u32) -> Result<Vec<ChapterSpan<'_>>, ExportError> {
    if chapters.len() > MAX_CHAPTERS {
        return Err(ExportError::TooManyChapters {
            count: chapters.len(),
        });
    }
    if chapters.first().is_some_and(|c| c.start_ms != 0) {
        return Err(ExportError::FirstChapterNotAtZero);
    }
    if chapters.windows(2).any(|w| w[1].start_ms <= w[0].start_ms) {
        return Err(ExportError::ChaptersNotSorted);
    }
    let total = u64::from(total_ms);
    if let Some(index) = chapters.iter().position(|c| c.start_ms >= total) {
        return Err(ExportError::ChapterOutOfRange { index });
    }
    let ends = chapters
        .iter()
        .skip(1)
        .map(|c| c.start_ms)
        .chain(std::iter::once(total));
    Ok(chapters
        .iter()
        .zip(ends)
        .map(|(c, end)| ChapterSpan {
            title: chapters::truncate_title(&c.title),
            start_ms: c.start_ms,
            // 起点都已小于 total_ms（u32），差值不会超过 u32
            duration_ms: u32::try_from(end - c.start_ms).unwrap_or(u32::MAX),
        })
        .collect())
}

/// 计算好的样本大小和 mdat 长度；偏移量要等 moov 长度确定后才能算。
struct Layout {
    frame_sizes: Vec<u32>,
    text_sizes: Vec<u32>,
    text_len: u64,
    mdat_payload_len: u64,
    audio_specific_config: [u8; 2],
    sample_rate: u32,
    kind: FileKind,
    gapless: Option<Gapless>,
}

impl Layout {
    fn new(
        frame_sizes: Vec<u32>,
        text: &[Vec<u8>],
        asc: [u8; 2],
        sample_rate: u32,
        kind: FileKind,
        gapless: Option<Gapless>,
    ) -> Self {
        let text_sizes = chapters::sample_sizes(text);
        let text_len: u64 = text_sizes.iter().map(|&s| u64::from(s)).sum();
        let audio_len: u64 = frame_sizes.iter().map(|&s| u64::from(s)).sum();
        Self {
            frame_sizes,
            text_sizes,
            text_len,
            mdat_payload_len: text_len + audio_len,
            audio_specific_config: asc,
            sample_rate,
            kind,
            gapless,
        }
    }

    /// moov 的长度和其中写的偏移量无关，所以先用 0 偏移生成一次量出长度，再生成真正的。
    fn ftyp_and_moov(
        &self,
        spans: &[ChapterSpan],
        meta: &M4bMeta,
        duration_ms: u32,
    ) -> Result<Vec<u8>, ExportError> {
        let ftyp = mp4::ftyp(self.kind);
        let probe = self.moov(spans, meta, duration_ms, 0);
        let data_start = (ftyp.len() + probe.len()) as u64 + MDAT_HEADER_LEN;
        if data_start + self.mdat_payload_len > u64::from(u32::MAX) {
            return Err(ExportError::TooLarge);
        }
        let data_start = u32::try_from(data_start).map_err(|_| ExportError::TooLarge)?;
        Ok([ftyp, self.moov(spans, meta, duration_ms, data_start)].concat())
    }

    fn moov(&self, spans: &[ChapterSpan], meta: &M4bMeta, duration_ms: u32, start: u32) -> Vec<u8> {
        let has_chapters = !spans.is_empty();
        let audio_offset = start + u32::try_from(self.text_len).unwrap_or(0);
        let audio = AudioTrack {
            frame_sizes: &self.frame_sizes,
            audio_specific_config: self.audio_specific_config,
            sample_rate: self.sample_rate,
            duration_ms,
            data_offset: audio_offset,
            chapter_track_id: has_chapters.then_some(CHAPTER_TRACK_ID),
            avg_bitrate: self.avg_bitrate(duration_ms),
            priming_samples: self.gapless.map(|g| g.priming_samples),
        };
        let next_track_id = if has_chapters {
            CHAPTER_TRACK_ID + 1
        } else {
            2
        };
        let mut children = vec![mp4::mvhd(duration_ms, next_track_id), audio.to_trak()];
        let frames = self.frame_sizes.len() as u64;
        let smpb = self.gapless.map(|g| gapless_smpb(g, frames));
        let mut udta = vec![mp4::meta(meta, smpb.as_deref())];
        if has_chapters {
            let sizes = &self.text_sizes;
            children.push(chapters::text_trak(
                CHAPTER_TRACK_ID,
                spans,
                sizes,
                start,
                duration_ms,
            ));
            udta.push(chapters::chpl(spans));
        }
        children.push(container(b"udta", &udta));
        container(b"moov", &children)
    }

    fn avg_bitrate(&self, duration_ms: u32) -> u32 {
        let audio_bytes = self.mdat_payload_len - self.text_len;
        let bps = audio_bytes * 8 * 1000 / u64::from(duration_ms.max(1));
        u32::try_from(bps).unwrap_or(u32::MAX)
    }
}
