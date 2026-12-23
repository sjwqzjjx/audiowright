// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 输出格式测试的共用部分：记下格式的假编码器、整本导出、M4B 原子读取和响度测量。
//! 依赖测试根里的 `mod common;`。

#![allow(dead_code)]

use crate::common::{Fixture, f32le, narrated, ready_chapter};
use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportChannels, ExportError,
    ExportListener, ExportOptions, ExportProgress, ExportSampleRate, ExportSettings, ExportSplit,
    ExportedFile, LoudnessPreset, export_book,
};
use std::sync::{Arc, Mutex};

pub const PRIMING: u32 = 2112;

/// 假编码器：记下 begin 的采样率、声道和收到的 PCM（交错），每满 1024 帧出一帧。
#[derive(Default)]
pub struct FakeEncoder {
    pub formats: Mutex<Vec<(u32, u32)>>,
    pub files: Mutex<Vec<Vec<f32>>>,
    pub pending: Mutex<u64>,
}

impl FakeEncoder {
    fn channels(&self) -> u64 {
        u64::from(self.formats.lock().unwrap().last().unwrap().1)
    }
}

impl AacFrameEncoder for FakeEncoder {
    fn begin(&self, rate: u32, channels: u32, _: u32) -> Result<AacEncoderSetup, EncoderError> {
        self.formats.lock().unwrap().push((rate, channels));
        self.files.lock().unwrap().push(Vec::new());
        *self.pending.lock().unwrap() = u64::from(PRIMING);
        Ok(AacEncoderSetup {
            audio_specific_config: aw_export::aac_lc_config(rate, channels as u8)
                .unwrap()
                .to_vec(),
            priming_samples: PRIMING,
        })
    }

    fn encode(&self, pcm: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        let samples = f32le(&pcm);
        let frames = samples.len() as u64 / self.channels();
        self.files
            .lock()
            .unwrap()
            .last_mut()
            .unwrap()
            .extend(samples);
        let mut pending = self.pending.lock().unwrap();
        *pending += frames;
        let n = *pending / 1024;
        *pending %= 1024;
        Ok((0..n).map(|_| vec![0x21; 12]).collect())
    }

    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError> {
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        Ok((0..pending.div_ceil(1024))
            .map(|_| vec![0x21; 12])
            .collect())
    }
}

pub struct Quiet;

impl ExportListener for Quiet {
    fn on_progress(&self, _: ExportProgress) {}
    fn on_file_finished(&self, _: ExportedFile) {}
}

pub fn ready(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

pub fn set_format(
    f: &Fixture,
    rate: ExportSampleRate,
    channels: ExportChannels,
    p: LoudnessPreset,
) {
    let s = f.project.export_settings().unwrap();
    f.project
        .save_export_settings(ExportSettings {
            sample_rate: rate,
            channels,
            loudness: p,
            ..s
        })
        .unwrap();
}

pub struct Run {
    pub file: ExportedFile,
    pub enc: Arc<FakeEncoder>,
    pub data: Vec<u8>,
    pub srt: String,
    pub cue: String,
    pub _dir: tempfile::TempDir,
}

/// 按书上保存的设置导出整本，`bitrate_kbps` 为 0 时用书上保存的码率。
pub async fn try_run(
    f: &Fixture,
    dir: &tempfile::TempDir,
    enc: Arc<FakeEncoder>,
    bitrate_kbps: u32,
) -> Result<Vec<ExportedFile>, ExportError> {
    let opts = ExportOptions {
        split: ExportSplit::WholeBook,
        volume_ids: None,
        out_dir: dir.path().to_string_lossy().into_owned(),
        bitrate_kbps,
        srt: true,
        accept_mix_issues: false,
    };
    export_book(
        f.project.clone(),
        opts,
        enc,
        Arc::new(Quiet),
        CancelToken::new(),
    )
    .await
}

pub async fn run(f: &Fixture) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder::default());
    let mut files = try_run(f, &dir, enc.clone(), 0).await.expect("导出");
    let file = files.remove(0);
    let data = std::fs::read(&file.path).unwrap();
    let srt = std::fs::read_to_string(file.srt_path.as_ref().unwrap()).unwrap();
    let cue = std::fs::read_to_string(file.cue_path.as_ref().unwrap()).unwrap();
    Run {
        file,
        enc,
        data,
        srt,
        cue,
        _dir: dir,
    }
}

pub fn be32(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
}

/// 第一个 `kind` 原子的正文起点（音频轨排在章节轨前面）。
pub fn body(d: &[u8], kind: &[u8; 4]) -> usize {
    d.windows(4).position(|w| w == kind).expect("缺原子") + 4
}

/// 音频轨 elst 的 segment_duration（电影时间单位，毫秒）。
pub fn elst_duration(d: &[u8]) -> u32 {
    be32(d, body(d, b"elst") + 8)
}

/// (stsd 声道数, stsd 采样率, 音频轨 mdhd timescale, mdhd 时长, elst media_time, mvhd 时长 ms)
pub fn audio_fields(d: &[u8]) -> (u32, u32, u32, u32, u32, u32) {
    let mp4a = body(d, b"mp4a");
    let mdhd = body(d, b"mdhd");
    assert_eq!(d[mdhd], 0, "mdhd 版本 0");
    let elst = body(d, b"elst");
    let mvhd = body(d, b"mvhd");
    (
        u32::from(u16::from_be_bytes([d[mp4a + 16], d[mp4a + 17]])),
        be32(d, mp4a + 24) >> 16,
        be32(d, mdhd + 12),
        be32(d, mdhd + 16),
        be32(d, elst + 12),
        be32(d, mvhd + 16),
    )
}

/// iTunSMPB 里的 (前导, 尾部补齐, 有效样本数)。
pub fn smpb(d: &[u8]) -> (u32, u32, u64) {
    let at = d.windows(8).position(|w| w == b"iTunSMPB").unwrap();
    let text = String::from_utf8_lossy(&d[at..at + 200]).into_owned();
    let start = text.find(" 00000000 ").unwrap();
    let parts: Vec<&str> = text[start..].split_whitespace().collect();
    (
        u32::from_str_radix(parts[1], 16).unwrap(),
        u32::from_str_radix(parts[2], 16).unwrap(),
        u64::from_str_radix(&parts[3][..16], 16).unwrap(),
    )
}

/// 按 BS.1770 把各声道功率相加的积分响度（交错 PCM）。
pub fn file_lufs(pcm: &[f32], channels: usize, rate: u32) -> f64 {
    let left: Vec<f32> = pcm.iter().step_by(channels).copied().collect();
    // 双单声道：每个声道一样，相加后比单个声道高 10·log10(声道数)
    aw_dsp::measure_lufs(&left, rate).unwrap() + 10.0 * (channels as f64).log10()
}

/// 整章 RMS（dBFS，含停顿）。
pub fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

pub fn left(pcm: &[f32]) -> Vec<f32> {
    pcm.iter().step_by(2).copied().collect()
}
