// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 输出格式（采样率 24 / 44.1 / 48 kHz，单声道 / 立体声）：设置按书保存；默认 24 kHz 单声道与 M1
//! 逐位相同；换采样率后 M4B 的 stsd、mdhd、elst、iTunSMPB、章节都跟着变；SRT、cue 时间不变。

mod common;
mod export_format_common;

use aw_ffi::{ExportChannels, ExportError, ExportSampleRate, ExportedFile, LoudnessPreset};
use common::{Fixture, create, make_ready_with, narrated, segment_ids, tone_for};
use export_format_common::{
    FakeEncoder, PRIMING, Run, audio_fields, be32, body, elst_duration, file_lufs, left, ready,
    rms_db, run, set_format, smpb, try_run,
};
use std::sync::Arc;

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

/// 复审 I1（方案 a）：立体声是左右相同的双单声道。
/// - 标准：不补偿，每声道样本与单声道逐位相同（听感与单声道、App 内试听一致）；
/// - 播客：补偿 -3.01 dB，立体声文件按 BS.1770（声道功率相加）测是 -16 LUFS（AES TD1004）；
/// - ACX：按各声道 RMS 计，不补偿，每声道与单声道逐位相同、RMS 在 -23～-18 dB。
#[tokio::test]
async fn stereo_is_dual_mono_and_only_podcast_is_compensated() {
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
        match preset {
            LoudnessPreset::Podcast => {
                let lufs = file_lufs(&s, 2, 24_000);
                println!("F-METRIC 播客 24 kHz 立体声文件 {lufs:.2} LUFS");
                assert!((lufs + 16.0).abs() <= 0.1, "播客立体声 {lufs:.2} LUFS");
            }
            LoudnessPreset::Standard => assert_eq!(left(&s), m, "标准立体声每声道应与单声道相同"),
            LoudnessPreset::Acx => {
                assert_eq!(left(&s), m, "ACX 立体声每声道应与单声道相同");
                let rms = rms_db(&left(&s));
                assert!(
                    (-23.0..=-18.0).contains(&rms),
                    "ACX 立体声每声道 RMS {rms:.2}"
                );
            }
        }
    }
}

/// 复审 I1：重采样路径上，标准预设的立体声每声道也与同采样率单声道逐位相同。
#[tokio::test]
async fn standard_stereo_matches_mono_after_resampling() {
    let f = create();
    ready(&f);
    set_format(
        &f,
        ExportSampleRate::Hz48000,
        ExportChannels::Mono,
        LoudnessPreset::Standard,
    );
    let mono = run(&f).await;
    set_format(
        &f,
        ExportSampleRate::Hz48000,
        ExportChannels::Stereo,
        LoudnessPreset::Standard,
    );
    let stereo = run(&f).await;
    let m = mono.enc.files.lock().unwrap()[0].clone();
    let s = stereo.enc.files.lock().unwrap()[0].clone();
    assert_eq!(left(&s), m);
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
        // 复审 M6：elst 播放时长（电影时间）= 有效样本按输出采样率换算的毫秒数，与 mvhd 一致
        assert_eq!(elst_duration(&out.data), movie_ms);
        assert_eq!(out.file.duration_ms, base.file.duration_ms);
        assert_eq!(out.file.chapters, base.file.chapters);
        assert_eq!(out.cue, base.cue);
        assert_eq!(out.srt, base.srt);
    }
}

/// 复审 M4：Rust 导出接口自己校验码率范围（8～320 kbps），越界直接报错、一个文件都不写。
#[tokio::test]
async fn export_rejects_bitrate_out_of_range() {
    let f = create();
    ready(&f);
    for kbps in [7, 321, 1000] {
        let dir = tempfile::tempdir().unwrap();
        let err = try_run(&f, &dir, Arc::new(FakeEncoder::default()), kbps)
            .await
            .expect_err("码率越界应报错");
        assert!(
            matches!(&err, ExportError::Invalid { message } if message.contains("码率")),
            "{kbps} kbps：{err:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

/// 复审 M4：ACX / 播客用了界面不开放的低码率（44.1 / 48 kHz 低于 128 kbps，24 kHz 立体声低于 64 kbps）
/// 时照常导出，但给一条警告；24 kHz 单声道、标准预设、够高的码率都不警告。
#[tokio::test]
async fn low_bitrate_with_strict_preset_warns() {
    use ExportChannels::{Mono, Stereo};
    use ExportSampleRate::{Hz24000, Hz44100, Hz48000};
    use LoudnessPreset::{Acx, Podcast, Standard};
    let f = create();
    ready(&f);
    let warned = |files: &[ExportedFile]| files[0].warnings.iter().any(|w| w.contains("码率"));
    let cases = [
        (Hz48000, Mono, Podcast, 64, true),
        (Hz44100, Stereo, Acx, 96, true),
        (Hz48000, Mono, Podcast, 128, false),
        (Hz48000, Mono, Standard, 64, false),
        (Hz24000, Mono, Acx, 48, false),
        // 24 kHz 立体声 48 kbps：每声道 24 kbps，编码后响度掉约 1.5 LU
        (Hz24000, Stereo, Podcast, 48, true),
        (Hz24000, Stereo, Podcast, 64, false),
    ];
    for (rate, channels, preset, kbps, want) in cases {
        set_format(&f, rate, channels, preset);
        let dir = tempfile::tempdir().unwrap();
        let files = try_run(&f, &dir, Arc::new(FakeEncoder::default()), kbps)
            .await
            .expect("导出");
        let msg = format!(
            "{rate:?} {channels:?} {preset:?} {kbps}：{:?}",
            files[0].warnings
        );
        assert_eq!(warned(&files), want, "{msg}");
    }
}

/// 每章第一句（标题）：0.15 幅度的正弦上，100 ms 处叠一个 0.95 的脉冲（章首最大的样本）。
fn impulse_first_segment(f: &Fixture) {
    for c in narrated(f) {
        let id = segment_ids(f, c.id)[0];
        let mut samples: Vec<f32> = tone_for(id).iter().map(|v| v * 0.5).collect();
        samples[2_400] = 0.95;
        make_ready_with(&f.path, id, 1, &samples);
    }
}

fn argmax_in(x: &[f32], lo: usize, hi: usize) -> usize {
    (lo..hi.min(x.len()))
        .max_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs()))
        .unwrap()
}

/// 复审 M6：重采样后第 k 章的音频从 resampled_len(章起点) 开始。每章第一句里放一个脉冲，
/// 在 24 kHz 成品里的位置为 p，在 44.1 / 48 kHz 成品里应在 resampled_len(p) 上，偏差 ≤ 1 个样本。
#[tokio::test]
async fn chapter_audio_starts_at_resampled_chapter_start() {
    let f = create();
    ready(&f);
    impulse_first_segment(&f);
    let base = run(&f).await;
    let pcm24 = base.enc.files.lock().unwrap()[0].clone();
    // 章首有约 1.5 s 的引导停顿，脉冲在标题句里 100 ms 处
    let window_ms = 2_000;
    let at24: Vec<usize> = base
        .file
        .chapters
        .iter()
        .map(|c| {
            let lo = c.start_ms as usize * 24;
            argmax_in(&pcm24, lo, lo + window_ms * 24)
        })
        .collect();
    assert_eq!(at24.len(), 3, "三章都应找到脉冲");
    for (rate, hz) in [
        (ExportSampleRate::Hz44100, 44_100u32),
        (ExportSampleRate::Hz48000, 48_000),
    ] {
        set_format(&f, rate, ExportChannels::Mono, LoudnessPreset::Standard);
        let out = run(&f).await;
        let pcm = out.enc.files.lock().unwrap()[0].clone();
        for (k, &p) in at24.iter().enumerate() {
            let want = aw_dsp::resampled_len(p as u64, 24_000, hz) as usize;
            let got = argmax_in(&pcm, want.saturating_sub(50), want + 50);
            assert!(
                got.abs_diff(want) <= 1,
                "{hz} Hz 第 {} 章脉冲在 {got}，应在 {want}",
                k + 1
            );
        }
    }
}

/// 章内第一句保留不足一毫秒的尾数，第二章第一句结束恰好跨过毫秒边界。
#[tokio::test]
async fn mixed_source_chapters_share_one_project_clock_and_output_frame_count() {
    let f = create();
    ready(&f);
    let project = aw_project::Project::open(&f.path).unwrap();
    let cache = aw_render::AudioCache::new(&f.path);
    let mut starts = Vec::new();
    let mut total = 0_u64;
    let mut expected_cue = String::new();
    for (index, (chapter, (rate, extra))) in narrated(&f)
        .iter()
        .zip([(24_000, 23_u32), (44_100, 5), (48_000, 19)])
        .enumerate()
    {
        starts.push(total);
        let segments = project.assembly_segments(chapter.id).unwrap();
        let mut duration = 0;
        let mut previous = None;
        let mut pause = false;
        for (i, segment) in segments.iter().enumerate() {
            if let Some(ms) = segment.pause_ms {
                duration += u64::from(ms) * 48;
                pause = true;
                continue;
            }
            let here = (segment.kind, segment.para_idx);
            let gap = match previous {
                _ if pause => 0,
                None => 1500,
                Some((aw_project::SegmentKind::Heading, _)) => 1000,
                Some((_, p)) if p != here.1 => 600,
                Some((k, _)) if k != here.0 => 250,
                _ => 120,
            };
            pause = false;
            previous = Some(here);
            duration += gap * 48_u64;
            let key = project.candidate(segment.id).unwrap().render_key.unwrap();
            let frames = rate / 2 + if i == 0 { extra } else { 0 };
            let pcm: Vec<u8> = (0..frames)
                .flat_map(|n| {
                    (0.2 * (n as f32 * std::f32::consts::TAU * 440.0 / rate as f32).sin())
                        .to_le_bytes()
                })
                .collect();
            cache.write(&key, rate, &pcm).unwrap();
            let start = total + duration;
            duration += (u64::from(frames) * 48_000 + u64::from(rate / 2)) / u64::from(rate);
            if index == 1 && i == 0 {
                let stamp =
                    |frame: u64| format!("00:00:{:02},{:03}", frame / 48_000, frame / 48 % 1000);
                expected_cue = format!(
                    "{} --> {}\n{}",
                    stamp(start),
                    stamp(total + duration),
                    segment.text_raw
                );
                assert_ne!((total + duration) / 48, total / 48 + duration / 48);
            }
        }
        total += duration + 1500 * 48;
    }
    assert_eq!(starts.len(), 3);
    assert!(!expected_cue.is_empty());
    for (rate, hz) in [
        (ExportSampleRate::Hz24000, 24_000),
        (ExportSampleRate::Hz44100, 44_100),
        (ExportSampleRate::Hz48000, 48_000),
    ] {
        set_format(&f, rate, ExportChannels::Stereo, LoudnessPreset::Standard);
        let out = run(&f).await;
        let output = |n: u64| (n * hz + 24_000) / 48_000;
        assert_eq!(out.file.sample_rate, hz as u32);
        assert_eq!(out.file.project_frames, total);
        assert_eq!(out.file.output_frames, output(total));
        assert_eq!(
            out.enc.files.lock().unwrap()[0].len() as u64,
            2 * output(total)
        );
        assert_eq!(smpb(&out.data).2, output(total));
        assert!(
            out.srt.contains(&expected_cue),
            "{expected_cue}\n{}",
            out.srt
        );
        let data = &out.data;
        let second = |kind: &[u8; 4]| {
            let first = body(data, kind);
            first + body(&data[first..], kind)
        };
        let mdhd = second(b"mdhd");
        assert_eq!(be32(data, mdhd + 12), hz as u32);
        assert_eq!(u64::from(be32(data, mdhd + 16)), output(total));
        let mut chpl = body(data, b"chpl") + 9;
        let mut stts = second(b"stts") + 8;
        let mut text_start = 0;
        for (&start, c) in starts.iter().zip(&out.file.chapters) {
            assert_eq!((c.start_frame, c.start_ms), (start, start / 48));
            let ticks = u64::from_be_bytes(data[chpl..chpl + 8].try_into().unwrap());
            assert_eq!(ticks, (output(start) * 10_000_000 + hz / 2) / hz);
            chpl += 9 + usize::from(data[chpl + 8]);
            assert_eq!(text_start, output(start));
            assert_eq!(be32(data, stts), 1);
            text_start += u64::from(be32(data, stts + 4));
            stts += 8;
        }
        assert_eq!(text_start, output(total));
        #[cfg(target_os = "macos")]
        if hz == 44_100 {
            verify_apple_m4b(&out);
        }
    }
}

/// macOS 上把混采样率用例的 PCM 交给 App 自用的 AudioToolbox 编码器。
/// 不依赖模型、网络或生成的 Swift 绑定。
#[cfg(target_os = "macos")]
fn verify_apple_m4b(out: &Run) {
    use aw_export::{Gapless, M4bMeta, M4bWriter};
    use std::process::Command;

    let dir = out._dir.path();
    let input = dir.join("input.f32");
    let path = dir.join("apple.m4b");
    let pcm: Vec<u8> = out.enc.files.lock().unwrap()[0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    std::fs::write(&input, pcm).unwrap();
    let swift = |source: &str, path: &std::path::Path| {
        let result = Command::new("swift")
            .env(
                "CLANG_MODULE_CACHE_PATH",
                std::env::var_os("CLANG_MODULE_CACHE_PATH")
                    .unwrap_or_else(|| dir.join("clang").into_os_string()),
            )
            .env(
                "SWIFT_MODULECACHE_PATH",
                std::env::var_os("SWIFT_MODULECACHE_PATH")
                    .unwrap_or_else(|| dir.join("swift").into_os_string()),
            )
            .args(["-e", source])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let packets = swift(
        concat!(
            include_str!("../../../app/Audiowright/AacEncoder.swift"),
            r#"
let input = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
// 部分沙箱不提供系统 AAC 编码器。其余帧数、章节与字幕检查不依赖该组件。
if AacEncoder.availableBitratesKbps(sampleRate: 44100, channels: 2).isEmpty {
    print("AAC unavailable")
    exit(0)
}
let encoder = try AacEncoder(sampleRate: 44100, channels: 2, bitrateKbps: 128)
let samples = input.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
let frames = try encoder.encode(samples) + encoder.finish()
let file = FileHandle.standardOutput
file.write(encoder.audioSpecificConfig)
func word(_ n: Int) {
    var size = UInt32(n).bigEndian
    file.write(withUnsafeBytes(of: &size) { Data($0) })
}
word(encoder.primingSamples)
for frame in frames {
    word(frame.count)
    file.write(frame)
}
"#
        ),
        &input,
    );
    if packets == b"AAC unavailable\n" {
        eprintln!("系统 AAC 编码器不可用，跳过 AVFoundation 读回");
        return;
    }
    let mut writer = M4bWriter::create(&path, 44_100, packets[..2].try_into().unwrap()).unwrap();
    writer.set_gapless(Gapless {
        priming_samples: be32(&packets, 2),
        valid_samples: out.file.output_frames,
    });
    let mut offset = 6;
    let mut frames = Vec::new();
    while offset < packets.len() {
        let size = be32(&packets, offset) as usize;
        offset += 4;
        frames.push(packets[offset..offset + size].to_vec());
        offset += size;
    }
    writer.push_frames(&frames).unwrap();
    let marks: Vec<_> = out
        .file
        .chapters
        .iter()
        .map(|c| (c.title.as_str(), (c.start_frame * 147 + 80) / 160))
        .collect();
    writer.finish_frames(&marks, &M4bMeta::default()).unwrap();
    let times = swift(
        r#"
import AVFoundation
let asset = AVURLAsset(url: URL(fileURLWithPath: CommandLine.arguments[1]))
let duration = try await asset.load(.duration)
let locales = try await asset.load(.availableChapterLocales)
let groups = try await asset.loadChapterMetadataGroups(
    withTitleLocale: locales.first ?? Locale(identifier: "und"), containingItemsWithCommonKeys: [.commonKeyTitle])
print(duration.seconds)
for g in groups { print(g.timeRange.start.seconds) }
"#,
        &path,
    );
    let times: Vec<f64> = std::str::from_utf8(&times)
        .unwrap()
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    assert_eq!(times.len(), 4);
    eprintln!(
        "AVFoundation 读回时长和章节起点（秒）{times:?}，有效帧数 {}",
        out.file.output_frames
    );
    assert!((times[0] * 44_100.0 - out.file.output_frames as f64).abs() <= 23.0);
    for (&time, (_, frame)) in times[1..].iter().zip(marks) {
        assert!(
            (time * 44_100.0 - frame as f64).abs() <= 1.0,
            "章节跳转 {time} 秒，期望 {frame} 帧"
        );
    }
}
