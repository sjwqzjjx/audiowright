// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 输出格式（采样率 24 / 44.1 / 48 kHz，单声道 / 立体声）：设置按书保存；默认 24 kHz 单声道与 M1
//! 逐位相同；换采样率后 M4B 的 stsd、mdhd、elst、iTunSMPB、章节都跟着变；SRT、cue 时间不变。

mod common;

use std::sync::{Arc, Mutex};

use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportChannels, ExportListener,
    ExportOptions, ExportProgress, ExportSampleRate, ExportSettings, ExportSplit, ExportedFile,
    LoudnessPreset, export_book,
};
use common::{Fixture, create, f32le, narrated, ready_chapter};

const PRIMING: u32 = 2112;

/// 假编码器：记下 begin 的采样率、声道和收到的 PCM（交错），每满 1024 帧出一帧。
#[derive(Default)]
struct FakeEncoder {
    formats: Mutex<Vec<(u32, u32)>>,
    files: Mutex<Vec<Vec<f32>>>,
    pending: Mutex<u64>,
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

struct Quiet;

impl ExportListener for Quiet {
    fn on_progress(&self, _: ExportProgress) {}
    fn on_file_finished(&self, _: ExportedFile) {}
}

fn ready(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

fn set_format(f: &Fixture, rate: ExportSampleRate, channels: ExportChannels, p: LoudnessPreset) {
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

struct Run {
    file: ExportedFile,
    enc: Arc<FakeEncoder>,
    data: Vec<u8>,
    srt: String,
    cue: String,
    _dir: tempfile::TempDir,
}

async fn run(f: &Fixture) -> Run {
    let dir = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder::default());
    let opts = ExportOptions {
        split: ExportSplit::WholeBook,
        volume_ids: None,
        out_dir: dir.path().to_string_lossy().into_owned(),
        bitrate_kbps: 0,
        srt: true,
    };
    let mut files: Vec<ExportedFile> = export_book(
        f.project.clone(),
        opts,
        enc.clone(),
        Arc::new(Quiet),
        CancelToken::new(),
    )
    .await
    .expect("导出");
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

fn be32(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
}

/// 第一个 `kind` 原子的正文起点（音频轨排在章节轨前面）。
fn body(d: &[u8], kind: &[u8; 4]) -> usize {
    d.windows(4).position(|w| w == kind).expect("缺原子") + 4
}

/// (stsd 声道数, stsd 采样率, 音频轨 mdhd timescale, mdhd 时长, elst media_time, mvhd 时长 ms)
fn audio_fields(d: &[u8]) -> (u32, u32, u32, u32, u32, u32) {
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
fn smpb(d: &[u8]) -> (u32, u32, u64) {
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

#[test]
fn format_defaults_to_24k_mono_and_round_trips() {
    let f = create();
    let s = f.project.export_settings().unwrap();
    assert_eq!(
        (s.sample_rate, s.channels),
        (ExportSampleRate::Hz24000, ExportChannels::Mono)
    );
    set_format(
        &f,
        ExportSampleRate::Hz48000,
        ExportChannels::Stereo,
        LoudnessPreset::Standard,
    );
    let again = aw_ffi::Project::open(f.path.to_string_lossy().into_owned())
        .unwrap()
        .export_settings()
        .unwrap();
    assert_eq!(
        (again.sample_rate, again.channels),
        (ExportSampleRate::Hz48000, ExportChannels::Stereo)
    );
}

/// 按 BS.1770 把各声道功率相加的积分响度（交错 PCM）。
fn file_lufs(pcm: &[f32], channels: usize, rate: u32) -> f64 {
    let left: Vec<f32> = pcm.iter().step_by(channels).copied().collect();
    // 双单声道：每个声道一样，相加后比单个声道高 10·log10(声道数)
    aw_dsp::measure_lufs(&left, rate).unwrap() + 10.0 * (channels as f64).log10()
}

/// 24 kHz 立体声：左右声道相同；按 LUFS 定目标的预设（标准、播客）给双单声道补偿 -3.01 dB，
/// 让立体声文件按 BS.1770（声道功率相加）测出来仍是目标响度；ACX 按各声道 RMS 计，不补偿。
#[tokio::test]
async fn stereo_is_dual_mono_and_keeps_file_loudness_on_target() {
    let f = create();
    ready(&f);
    for preset in [
        LoudnessPreset::Standard,
        LoudnessPreset::Podcast,
        LoudnessPreset::Acx,
    ] {
        set_format(&f, ExportSampleRate::Hz24000, ExportChannels::Mono, preset);
        let mono = run(&f).await;
        set_format(
            &f,
            ExportSampleRate::Hz24000,
            ExportChannels::Stereo,
            preset,
        );
        let stereo = run(&f).await;
        assert_eq!(*stereo.enc.formats.lock().unwrap(), vec![(24_000, 2)]);
        let m = mono.enc.files.lock().unwrap()[0].clone();
        let s = stereo.enc.files.lock().unwrap()[0].clone();
        assert_eq!(s.len(), m.len() * 2);
        assert!(s.chunks(2).all(|p| p[0] == p[1]), "左右声道应相同");
        assert_eq!(audio_fields(&stereo.data).0, 2);
        assert_eq!(stereo.file.chapters, mono.file.chapters);
        let (lm, ls) = (file_lufs(&m, 1, 24_000), file_lufs(&s, 2, 24_000));
        if preset == LoudnessPreset::Acx {
            assert_eq!(s.iter().step_by(2).copied().collect::<Vec<f32>>(), m);
        } else {
            assert!(
                (ls - lm).abs() <= 0.1,
                "{preset:?}：单声道 {lm:.2}，立体声 {ls:.2}"
            );
        }
    }
}

/// 48 kHz 立体声 / 44.1 kHz 单声道：M4B 的格式字段与时长跟着输出采样率走，
/// 章节起点、cue 表、SRT 时间与 24 kHz 完全一样，左右声道相同。
#[tokio::test]
async fn resampled_export_updates_m4b_fields_and_keeps_srt_and_cue_times() {
    let f = create();
    ready(&f);
    let base = run(&f).await;
    let base_frames = base.enc.files.lock().unwrap()[0].len() as u64;
    set_format(
        &f,
        ExportSampleRate::Hz24000,
        ExportChannels::Mono,
        LoudnessPreset::Podcast,
    );
    let podcast_24k = file_lufs(&run(&f).await.enc.files.lock().unwrap()[0], 1, 24_000);
    for (rate, hz, channels, ch) in [
        (
            ExportSampleRate::Hz48000,
            48_000u32,
            ExportChannels::Stereo,
            2u32,
        ),
        (ExportSampleRate::Hz44100, 44_100, ExportChannels::Mono, 1),
    ] {
        set_format(&f, rate, channels, LoudnessPreset::Podcast);
        let out = run(&f).await;
        assert_eq!(*out.enc.formats.lock().unwrap(), vec![(hz, ch)]);
        let pcm = out.enc.files.lock().unwrap()[0].clone();
        let frames = pcm.len() as u64 / u64::from(ch);
        assert_eq!(frames, aw_dsp::resampled_len(base_frames, 24_000, hz));
        if ch == 2 {
            assert!(pcm.chunks(2).all(|p| p[0] == p[1]), "左右声道应相同");
        }
        let lufs = file_lufs(&pcm, ch as usize, hz);
        println!(
            "F-METRIC 播客 {hz} Hz {ch} 声道：{lufs:.2} LUFS（24 kHz 单声道 {podcast_24k:.2}）"
        );
        assert!(
            (lufs - podcast_24k).abs() <= 0.1,
            "{hz} Hz {ch} 声道 {lufs:.2}"
        );
        let (stsd_ch, stsd_rate, timescale, media, elst_start, movie_ms) = audio_fields(&out.data);
        assert_eq!((stsd_ch, stsd_rate, timescale), (ch, hz, hz));
        assert_eq!(elst_start, PRIMING, "elst 的前导按输出采样率的样本数");
        let total_frames = (frames + u64::from(PRIMING)).div_ceil(1024) * 1024;
        assert_eq!(u64::from(media), total_frames);
        let (priming, padding, valid) = smpb(&out.data);
        assert_eq!((priming, valid), (PRIMING, frames));
        assert_eq!(
            u64::from(padding),
            total_frames - frames - u64::from(PRIMING)
        );
        assert_eq!(u64::from(movie_ms), frames * 1000 / u64::from(hz));
        assert_eq!(out.file.duration_ms, base.file.duration_ms);
        assert_eq!(out.file.chapters, base.file.chapters);
        assert_eq!(out.cue, base.cue);
        assert_eq!(out.srt, base.srt);
    }
}
