// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! AAC 前导与尾部补齐：`elst`（媒体起点 = 前导样本数）和 `iTunSMPB`。

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use aw_export::{Chapter, ExportError, Gapless, M4bMeta, M4bWriter};
use common::*;

const SAMPLE_RATE: u32 = 24_000;
const ASC: [u8; 2] = [0x13, 0x08];
const FRAME: u64 = 1024;
const PRIMING: u32 = 2112;

fn fake_frames(n: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            let mut f = (i as u32).to_be_bytes().to_vec();
            f.extend(std::iter::repeat_n(0xAB, 2 + i % 8));
            f
        })
        .collect()
}

fn meta() -> M4bMeta {
    M4bMeta {
        title: "书".into(),
        author: "作者".into(),
        cover: None,
        ..M4bMeta::default()
    }
}

fn chapters() -> Vec<Chapter> {
    vec![
        Chapter {
            title: "一".into(),
            start_ms: 0,
        },
        Chapter {
            title: "二".into(),
            start_ms: 1_500,
        },
    ]
}

fn write(
    out: &Path,
    frames: &[Vec<u8>],
    gapless: Option<Gapless>,
    chapters: &[Chapter],
) -> Result<(), ExportError> {
    let mut w = M4bWriter::create(out, SAMPLE_RATE, ASC)?;
    if let Some(g) = gapless {
        w.set_gapless(g);
    }
    w.push_frames(frames)?;
    w.finish(chapters, &meta())
}

fn audio_trak<'a>(data: &'a [u8]) -> Atom<'a> {
    find_all(data, &["moov", "trak"])
        .into_iter()
        .find(|t| &handler_of(data, t) == b"soun")
        .unwrap()
}

/// 30 秒的假帧（704 帧），有效样本 720000。
fn thirty_seconds() -> (Vec<Vec<u8>>, Gapless) {
    let valid = 30 * u64::from(SAMPLE_RATE);
    let frames = fake_frames((valid + u64::from(PRIMING)).div_ceil(FRAME) as usize);
    (
        frames,
        Gapless {
            priming_samples: PRIMING,
            valid_samples: valid,
        },
    )
}

#[test]
fn writes_elst_with_priming_as_media_time() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.m4b");
    let (frames, gapless) = thirty_seconds();
    write(&out, &frames, Some(gapless), &chapters()).unwrap();
    let data = std::fs::read(&out).unwrap();

    let trak = audio_trak(&data);
    let elst = find_in(&data, &trak, &["edts", "elst"]).expect("没有 elst");
    assert_eq!(elst.body[0], 0, "elst version");
    assert_eq!(be_u32(elst.body, 4), 1, "条目数");
    assert_eq!(be_u32(elst.body, 8), 30_000, "segment_duration（毫秒）");
    assert_eq!(be_u32(elst.body, 12), PRIMING, "media_time");
    assert_eq!(be_u32(elst.body, 16), 0x0001_0000, "media_rate");

    // edts 紧跟 tkhd
    let kinds: Vec<[u8; 4]> = children(&data, trak.offset, trak.offset + trak.body.len())
        .iter()
        .map(|a| a.kind)
        .collect();
    assert_eq!(&kinds[..2], &[*b"tkhd", *b"edts"]);

    // 展示时长都按有效样本算；媒体时长仍是全部帧
    let mvhd = find(&data, &["moov", "mvhd"]).unwrap();
    assert_eq!(be_u32(mvhd.body, 16), 30_000);
    let tkhd = find_in(&data, &trak, &["tkhd"]).unwrap();
    assert_eq!(be_u32(tkhd.body, 20), 30_000);
    let mdhd = find_in(&data, &trak, &["mdia", "mdhd"]).unwrap();
    assert_eq!(
        u64::from(be_u32(mdhd.body, 16)),
        frames.len() as u64 * FRAME
    );
}

#[test]
fn writes_itunsmpb() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.m4b");
    let (frames, gapless) = thirty_seconds();
    write(&out, &frames, Some(gapless), &chapters()).unwrap();
    let data = std::fs::read(&out).unwrap();

    let ilst = find(&data, &["moov", "udta", "meta", "ilst"]).unwrap();
    let free = children(&data, ilst.offset, ilst.offset + ilst.body.len())
        .into_iter()
        .find(|a| &a.kind == b"----")
        .expect("没有 ---- 项");
    let parts = children(&data, free.offset, free.offset + free.body.len());
    let kinds: Vec<[u8; 4]> = parts.iter().map(|a| a.kind).collect();
    assert_eq!(kinds, vec![*b"mean", *b"name", *b"data"]);
    assert_eq!(&parts[0].body[4..], b"com.apple.iTunes");
    assert_eq!(&parts[1].body[4..], b"iTunSMPB");
    assert_eq!(be_u32(parts[2].body, 0), 1, "UTF-8 类型");
    let padding = frames.len() as u64 * FRAME - u64::from(PRIMING) - gapless.valid_samples;
    let expected = format!(
        " 00000000 {:08X} {:08X} {:016X}{}",
        PRIMING,
        padding,
        gapless.valid_samples,
        " 00000000".repeat(8)
    );
    assert_eq!(std::str::from_utf8(&parts[2].body[8..]).unwrap(), expected);
}

#[test]
fn without_gapless_has_no_edts_or_itunsmpb() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.m4b");
    let (frames, _) = thirty_seconds();
    write(&out, &frames, None, &chapters()).unwrap();
    let data = std::fs::read(&out).unwrap();
    assert!(find_in(&data, &audio_trak(&data), &["edts"]).is_none());
    assert!(!data.windows(8).any(|w| w == b"iTunSMPB"));
}

#[test]
fn rejects_gapless_beyond_encoded_samples() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.m4b");
    let frames = fake_frames(10);
    let gapless = Gapless {
        priming_samples: PRIMING,
        valid_samples: 10 * FRAME - u64::from(PRIMING) + 1,
    };
    let err = write(&out, &frames, Some(gapless), &[]).unwrap_err();
    assert!(matches!(err, ExportError::InvalidGapless { .. }), "{err:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn rejects_zero_valid_samples() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.m4b");
    let gapless = Gapless {
        priming_samples: PRIMING,
        valid_samples: 0,
    };
    let err = write(&out, &fake_frames(10), Some(gapless), &[]).unwrap_err();
    assert!(matches!(err, ExportError::InvalidGapless { .. }), "{err:?}");
}

// ---------- 端到端：真实 AAC 帧（Swift AacEncoder 编的 3 秒 1 kHz 正弦） ----------

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// 读金样本：帧、以及 sine_24k.gapless 里的（前导，有效样本数）。
fn real_sine() -> (Vec<Vec<u8>>, Gapless) {
    let aac = std::fs::read(fixture("sine_24k.aac")).unwrap();
    let sizes: Vec<usize> = std::fs::read_to_string(fixture("sine_24k.sizes"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().parse().unwrap())
        .collect();
    let mut offset = 0;
    let frames = sizes
        .iter()
        .map(|&n| {
            offset += n;
            aac[offset - n..offset].to_vec()
        })
        .collect();
    let gapless = std::fs::read_to_string(fixture("sine_24k.gapless")).unwrap();
    let mut it = gapless
        .split_whitespace()
        .map(|v| v.parse::<u64>().unwrap());
    let (priming, valid) = (it.next().unwrap(), it.next().unwrap());
    (
        frames,
        Gapless {
            priming_samples: priming as u32,
            valid_samples: valid,
        },
    )
}

fn tool_exists(name: &str) -> bool {
    Command::new("/usr/bin/which")
        .arg(name)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// AVFoundation 读出的时长（秒）。
fn avfoundation_duration(file: &Path) -> f64 {
    let script = r#"
import AVFoundation
let asset = AVURLAsset(url: URL(fileURLWithPath: CommandLine.arguments[1]))
let sem = DispatchSemaphore(value: 0)
Task {
    defer { sem.signal() }
    let d = (try? await asset.load(.duration).seconds) ?? -1
    print(d)
}
sem.wait()
"#;
    let out = Command::new("swift")
        .args(["-e", script])
        .arg(file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

/// ffprobe 读出音频流的（start_time, duration）秒。
fn ffprobe_times(file: &Path) -> (f64, f64) {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=start_time,duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(file)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let field = |key: &str| -> f64 {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("ffprobe 没有 {key}：{text}"))
            .parse()
            .unwrap()
    };
    (field("start_time"), field("duration"))
}

/// 两个播放器读出的时长都和有效样本时长相差不到 1 帧；ffprobe 的 start_time 为 0。
fn assert_players_match(file: &Path, valid_secs: f64) {
    let one_frame = FRAME as f64 / f64::from(SAMPLE_RATE);
    if cfg!(target_os = "macos") && tool_exists("swift") {
        let d = avfoundation_duration(file);
        assert!(
            (d - valid_secs).abs() < one_frame,
            "AVFoundation 时长 {d}，有效样本时长 {valid_secs}"
        );
    }
    if tool_exists("ffprobe") {
        let (start, d) = ffprobe_times(file);
        assert!(start.abs() < one_frame, "ffprobe start_time {start}");
        assert!(
            (d - valid_secs).abs() < one_frame,
            "ffprobe 时长 {d}，有效样本时长 {valid_secs}"
        );
    }
}

#[test]
fn players_report_valid_duration_with_elst() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("sine.m4b");
    let (frames, gapless) = real_sine();
    assert_eq!(gapless.priming_samples, PRIMING);
    write(&out, &frames, Some(gapless), &chapters()).unwrap();
    assert_players_match(&out, gapless.valid_samples as f64 / f64::from(SAMPLE_RATE));
}

/// 对照：不写 elst 时 AVFoundation 把前导和尾部补齐都算进时长，偏长 2 帧以上。
#[test]
fn without_elst_players_report_longer_duration() {
    if !(cfg!(target_os = "macos") && tool_exists("swift")) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("sine.m4b");
    let (frames, gapless) = real_sine();
    write(&out, &frames, None, &chapters()).unwrap();
    let valid_secs = gapless.valid_samples as f64 / f64::from(SAMPLE_RATE);
    let one_frame = FRAME as f64 / f64::from(SAMPLE_RATE);
    let d = avfoundation_duration(&out);
    assert!(d - valid_secs > 2.0 * one_frame, "AVFoundation 时长 {d}");
}

/// 缺少 roll 分组时 AVAssetReader 会额外裁掉 2112 个有效帧，音频相对章标提前。
#[test]
fn aac_roll_group_covers_every_packet_once() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("roll.m4b");
    let (frames, gapless) = thirty_seconds();
    write(&out, &frames, Some(gapless), &chapters()).unwrap();
    let bytes = std::fs::read(out).unwrap();
    let trak = audio_trak(&bytes);
    let stbl = find_in(&bytes, &trak, &["mdia", "minf", "stbl"]).unwrap();
    let sgpd = find_in(&bytes, &stbl, &["sgpd"]).expect("缺少 AAC 预滚描述");
    assert_eq!(sgpd.body[0], 1);
    assert_eq!(&sgpd.body[4..8], b"roll");
    assert_eq!(be_u32(sgpd.body, 8), 2);
    assert_eq!(be_u32(sgpd.body, 12), 1);
    assert_eq!(&sgpd.body[16..], &(-1i16).to_be_bytes());
    let sbgp = find_in(&bytes, &stbl, &["sbgp"]).expect("缺少 AAC 分组");
    assert_eq!(&sbgp.body[4..8], b"roll");
    assert_eq!(be_u32(sbgp.body, 8), 1);
    assert_eq!(be_u32(sbgp.body, 12) as usize, frames.len());
    assert_eq!(be_u32(sbgp.body, 16), 1);
}
