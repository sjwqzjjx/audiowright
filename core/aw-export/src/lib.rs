// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出：把 AAC 帧封装成带章节、元数据和封面的 M4B。
//!
//! 文件布局：`ftyp` → `moov`（放在前面，播放器打开快）→ `mdat`（先是章节标题样本，再是音频帧）。

mod chapters;
mod mp4;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use chapters::{ChapterSpan, MAX_CHAPTERS};
use mp4::{AudioTrack, MOVIE_TIMESCALE, SAMPLES_PER_AAC_FRAME, container, u32_len};

const CHAPTER_TRACK_ID: u32 = 2;
const MDAT_HEADER_LEN: u64 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub title: String,
    pub start_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4bMeta {
    pub title: String,
    pub author: String,
    pub cover_jpeg: Option<Vec<u8>>,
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
    #[error("章节太多：{count} 章，最多 255 章")]
    TooManyChapters { count: usize },
    #[error("文件太大：超过 4 GB")]
    TooLarge,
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
/// 先写到同目录下的临时文件，成功后再改名，避免留下写了一半的文件。
pub fn write_m4b(
    out: &Path,
    aac_frames: &[Vec<u8>],
    audio_specific_config: [u8; 2],
    sample_rate: u32,
    chapters: &[Chapter],
    meta: &M4bMeta,
) -> Result<(), ExportError> {
    if aac_frames.is_empty() || sample_rate == 0 {
        return Err(ExportError::EmptyAudio);
    }
    let duration_ms = audio_duration_ms(aac_frames.len(), sample_rate)?;
    let spans = chapter_spans(chapters, duration_ms)?;
    let text_samples = chapters::text_samples(&spans);
    let layout = Layout::new(
        aac_frames,
        &text_samples,
        audio_specific_config,
        sample_rate,
    );
    let head = layout.ftyp_and_moov(&spans, meta, duration_ms)?;

    let tmp = partial_path(out);
    let result = write_file(
        &tmp,
        &head,
        layout.mdat_payload_len,
        &text_samples,
        aac_frames,
    );
    match result {
        Ok(()) => std::fs::rename(&tmp, out).map_err(ExportError::from),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn audio_duration_ms(frames: usize, sample_rate: u32) -> Result<u32, ExportError> {
    let samples = frames as u64 * u64::from(SAMPLES_PER_AAC_FRAME);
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
}

impl Layout {
    fn new(frames: &[Vec<u8>], text: &[Vec<u8>], asc: [u8; 2], sample_rate: u32) -> Self {
        let frame_sizes: Vec<u32> = frames.iter().map(|f| u32_len(f.len())).collect();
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
        }
    }

    /// moov 的长度和其中写的偏移量无关，所以先用 0 偏移生成一次量出长度，再生成真正的。
    fn ftyp_and_moov(
        &self,
        spans: &[ChapterSpan],
        meta: &M4bMeta,
        duration_ms: u32,
    ) -> Result<Vec<u8>, ExportError> {
        let ftyp = mp4::ftyp();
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
        };
        let next_track_id = if has_chapters {
            CHAPTER_TRACK_ID + 1
        } else {
            2
        };
        let mut children = vec![mp4::mvhd(duration_ms, next_track_id), audio.to_trak()];
        let mut udta = vec![mp4::meta(
            &meta.title,
            &meta.author,
            meta.cover_jpeg.as_deref(),
        )];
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

fn partial_path(out: &Path) -> PathBuf {
    let mut name = out.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    out.with_file_name(name)
}

fn write_file(
    path: &Path,
    head: &[u8],
    payload_len: u64,
    text_samples: &[Vec<u8>],
    frames: &[Vec<u8>],
) -> Result<(), ExportError> {
    let mut w = BufWriter::new(File::create(path)?);
    w.write_all(head)?;
    let mdat_size =
        u32::try_from(payload_len + MDAT_HEADER_LEN).map_err(|_| ExportError::TooLarge)?;
    w.write_all(&mdat_size.to_be_bytes())?;
    w.write_all(b"mdat")?;
    for chunk in text_samples.iter().chain(frames) {
        w.write_all(chunk)?;
    }
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}
