// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 流式 M4B / M4A 写入：边编码边 push 帧，内存里只留每帧大小（4 字节 / 帧）。
//!
//! 帧先写到同目录的 `<out>.partial.mdat`；`finish` 时写 `<out>.partial`
//! （`ftyp` + `moov` + `mdat` 头 + 章节标题样本 + 拷入帧数据），同步后改名为 `<out>`。
//! 任何一步失败、或者没调 `finish` 就丢弃，都会删掉两个临时文件。

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::mp4::{MOVIE_TIMESCALE, SAMPLES_PER_AAC_FRAME};
use crate::{
    Chapter, ExportError, Gapless, Layout, M4bMeta, audio_duration_ms, chapter_spans, chapters,
    gapless_duration_ms,
};

pub(crate) const MDAT_HEADER_LEN: u64 = 8;

/// 输出文件类型。M4A 用于每章一个文件：不写章节轨。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    M4b,
    M4a,
}

pub struct M4bWriter {
    out: PathBuf,
    partial: PathBuf,
    mdat_path: PathBuf,
    mdat: Option<BufWriter<File>>,
    frame_sizes: Vec<u32>,
    audio_bytes: u64,
    sample_rate: u32,
    asc: [u8; 2],
    kind: FileKind,
    gapless: Option<Gapless>,
    finished: bool,
}

fn with_suffix(out: &Path, suffix: &str) -> PathBuf {
    let mut name = out.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    out.with_file_name(name)
}

impl M4bWriter {
    /// 开始写 M4B。
    pub fn create(out: &Path, sample_rate: u32, asc: [u8; 2]) -> Result<Self, ExportError> {
        Self::create_with_kind(out, sample_rate, asc, FileKind::M4b)
    }

    pub fn create_with_kind(
        out: &Path,
        sample_rate: u32,
        asc: [u8; 2],
        kind: FileKind,
    ) -> Result<Self, ExportError> {
        if sample_rate == 0 {
            return Err(ExportError::EmptyAudio);
        }
        let channels = (asc[1] >> 3) & 0x0f;
        if crate::aac_lc_config(sample_rate, channels)? != asc {
            return Err(ExportError::UnsupportedFormat {
                sample_rate,
                channels,
            });
        }
        let mdat_path = with_suffix(out, ".partial.mdat");
        let mdat = BufWriter::new(File::create(&mdat_path)?);
        Ok(Self {
            out: out.to_path_buf(),
            partial: with_suffix(out, ".partial"),
            mdat_path,
            mdat: Some(mdat),
            frame_sizes: Vec::new(),
            audio_bytes: 0,
            sample_rate,
            asc,
            kind,
            gapless: None,
            finished: false,
        })
    }

    /// 追加原始 AAC 帧（每帧 1024 个采样，不带 ADTS 头）。
    pub fn push_frames(&mut self, frames: &[Vec<u8>]) -> Result<(), ExportError> {
        let mdat = self.mdat.as_mut().ok_or(ExportError::EmptyAudio)?;
        for frame in frames {
            let size = u32::try_from(frame.len()).map_err(|_| ExportError::TooLarge)?;
            self.audio_bytes += u64::from(size);
            if self.audio_bytes > crate::MAX_AUDIO_BYTES {
                return Err(ExportError::TooLarge);
            }
            mdat.write_all(frame)?;
            self.frame_sizes.push(size);
        }
        Ok(())
    }

    /// 设置前导样本数和有效样本数：`finish` 时写 `elst` 和 `iTunSMPB`，
    /// 电影、音频轨、章节轨的时长都改按有效样本换算。不调用时输出和以前逐字节相同。
    pub fn set_gapless(&mut self, gapless: Gapless) {
        self.gapless = Some(gapless);
    }

    /// 已写入的音频数据字节数。
    pub fn audio_bytes(&self) -> u64 {
        self.audio_bytes
    }

    pub fn frame_count(&self) -> u64 {
        self.frame_sizes.len() as u64
    }

    /// 已写入音频的时长（毫秒，向下取整）。
    pub fn duration_ms(&self) -> u64 {
        self.frame_count() * u64::from(SAMPLES_PER_AAC_FRAME) * u64::from(MOVIE_TIMESCALE)
            / u64::from(self.sample_rate)
    }

    /// 写 `ftyp + moov`，拷入帧数据，改名为最终文件。失败时不留任何文件。
    pub fn finish(self, chapters: &[Chapter], meta: &M4bMeta) -> Result<(), ExportError> {
        let marks: Vec<_> = chapters
            .iter()
            .map(|c| (c.title.as_str(), c.start_ms))
            .collect();
        self.finish_at(&marks, meta, MOVIE_TIMESCALE)
    }

    /// 章节起点使用输出 PCM 帧，排除 AAC 前导。文本轨和 chpl 不经过毫秒取整。
    pub fn finish_frames(
        self,
        chapters: &[(&str, u64)],
        meta: &M4bMeta,
    ) -> Result<(), ExportError> {
        let rate = self.sample_rate;
        self.finish_at(chapters, meta, rate)
    }

    fn finish_at(
        mut self,
        chapters: &[(&str, u64)],
        meta: &M4bMeta,
        timescale: u32,
    ) -> Result<(), ExportError> {
        let result = self.write_final(chapters, meta, timescale);
        if result.is_err() {
            let _ = std::fs::remove_file(&self.partial);
        }
        self.cleanup_mdat();
        self.finished = true;
        result
    }

    /// 放弃写入，删掉临时文件（丢弃时也会自动做）。
    pub fn abort(self) {}

    fn write_final(
        &mut self,
        chapters: &[(&str, u64)],
        meta: &M4bMeta,
        timescale: u32,
    ) -> Result<(), ExportError> {
        if self.frame_sizes.is_empty() {
            return Err(ExportError::EmptyAudio);
        }
        if self.kind == FileKind::M4a && !chapters.is_empty() {
            return Err(ExportError::ChaptersInM4a);
        }
        let duration_ms = match self.gapless {
            Some(g) => gapless_duration_ms(g, self.frame_count(), self.sample_rate)?,
            None => audio_duration_ms(self.frame_count(), self.sample_rate)?,
        };
        let total = if timescale == MOVIE_TIMESCALE {
            u64::from(duration_ms)
        } else {
            self.gapless.map_or_else(
                || self.frame_count() * u64::from(SAMPLES_PER_AAC_FRAME),
                |g| g.valid_samples,
            )
        };
        let (chapters, total, timescale) =
            fit_timescale(chapters, total, timescale, u64::from(duration_ms));
        let spans = chapter_spans(&chapters, total, timescale)?;
        let text_samples = chapters::text_samples(&spans);
        let layout = Layout::new(
            std::mem::take(&mut self.frame_sizes),
            &text_samples,
            self.asc,
            self.sample_rate,
            self.kind,
            self.gapless,
        );
        let head = layout.ftyp_and_moov(&spans, meta, duration_ms)?;
        if let Some(mdat) = self.mdat.take() {
            mdat.into_inner().map_err(|e| e.into_error())?;
        }
        let mdat_size = u32::try_from(layout.mdat_payload_len + MDAT_HEADER_LEN)
            .map_err(|_| ExportError::TooLarge)?;
        let mut w = BufWriter::new(File::create(&self.partial)?);
        w.write_all(&head)?;
        w.write_all(&mdat_size.to_be_bytes())?;
        w.write_all(b"mdat")?;
        for sample in &text_samples {
            w.write_all(sample)?;
        }
        std::io::copy(&mut File::open(&self.mdat_path)?, &mut w)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&self.partial, &self.out)?;
        Ok(())
    }

    fn cleanup_mdat(&mut self) {
        self.mdat = None;
        let _ = std::fs::remove_file(&self.mdat_path);
    }
}

impl Drop for M4bWriter {
    fn drop(&mut self) {
        if !self.finished {
            self.cleanup_mdat();
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

/// 章节文本轨每个样本的时长是 u32：按 48 kHz 计时，单章超过约 24.8 小时就放不下。
/// 这时整条章节轨退回 1000 Hz（毫秒）计时，章节位置精度降到毫秒，播放器照样能跳章。
fn fit_timescale<'a>(
    chapters: &[(&'a str, u64)],
    total: u64,
    timescale: u32,
    total_ms: u64,
) -> (Vec<(&'a str, u64)>, u64, u32) {
    let longest = chapters
        .iter()
        .map(|c| c.1)
        .skip(1)
        .chain(std::iter::once(total))
        .zip(chapters.iter().map(|c| c.1))
        .map(|(end, start)| end.saturating_sub(start))
        .max()
        .unwrap_or(0);
    if timescale == MOVIE_TIMESCALE || longest <= u64::from(u32::MAX) {
        return (chapters.to_vec(), total, timescale);
    }
    let scale = u128::from(timescale.max(1));
    let to_ms = |t: u64| ((u128::from(t) * u128::from(MOVIE_TIMESCALE) + scale / 2) / scale) as u64;
    let converted = chapters
        .iter()
        .map(|&(title, start)| (title, to_ms(start)))
        .collect();
    (converted, total_ms, MOVIE_TIMESCALE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_chapter_falls_back_to_milliseconds() {
        let rate = 48_000u32;
        let hour = u64::from(rate) * 3600;
        let chapters = [("一", 0), ("二", hour)];
        // 第二章 25 小时：按采样率计时放不下
        let total = hour * 26;
        let (fitted, total2, scale) = fit_timescale(&chapters, total, rate, 26 * 3_600_000);
        assert_eq!(scale, MOVIE_TIMESCALE);
        assert_eq!(fitted, [("一", 0), ("二", 3_600_000)]);
        assert_eq!(total2, 26 * 3_600_000);
        assert!(crate::chapter_spans(&fitted, total2, scale).is_ok());
        // 正常长度保持采样率计时
        let (same, t, s) = fit_timescale(&chapters, hour * 3, rate, 3 * 3_600_000);
        assert_eq!((same.as_slice(), t, s), (&chapters[..], hour * 3, rate));
        assert!(crate::chapter_spans(&chapters, hour * 26, rate).is_err());
    }
}
