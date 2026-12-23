// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 段 F：响度预设、导出元数据、cue 表（经 export_book 走完整流程，假编码器记下 PCM）。

mod common;

use std::sync::{Arc, Mutex};

use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportCoverChoice, ExportError,
    ExportListener, ExportMetadata, ExportOptions, ExportProgress, ExportSettings, ExportSplit,
    ExportedFile, LoudnessPreset, ProjectError, export_book,
};
use common::{Fixture, create, f32le, narrated, ready_chapter};

const PRIMING: u32 = 2112;

/// 假编码器：前导 + 每满 1024 个样本出一帧；记下每个文件收到的 PCM。
#[derive(Default)]
struct FakeEncoder {
    files: Mutex<Vec<Vec<f32>>>,
    pending: Mutex<u64>,
}

impl AacFrameEncoder for FakeEncoder {
    fn begin(&self, sample_rate: u32, _: u32, _: u32) -> Result<AacEncoderSetup, EncoderError> {
        self.files.lock().unwrap().push(Vec::new());
        *self.pending.lock().unwrap() = u64::from(PRIMING);
        Ok(AacEncoderSetup {
            audio_specific_config: aw_export::aac_lc_config(sample_rate, 1).unwrap().to_vec(),
            priming_samples: PRIMING,
        })
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        let samples = f32le(&pcm_f32le);
        let mut pending = self.pending.lock().unwrap();
        *pending += samples.len() as u64;
        self.files
            .lock()
            .unwrap()
            .last_mut()
            .unwrap()
            .extend(samples);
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

fn ready_all(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

async fn export(
    f: &Fixture,
    dir: &std::path::Path,
    split: ExportSplit,
) -> (Result<Vec<ExportedFile>, ExportError>, Arc<FakeEncoder>) {
    let enc = Arc::new(FakeEncoder::default());
    let opts = ExportOptions {
        split,
        volume_ids: None,
        out_dir: dir.to_string_lossy().into_owned(),
        bitrate_kbps: 64,
        srt: false,
        accept_mix_issues: false,
    };
    let r = export_book(
        f.project.clone(),
        opts,
        enc.clone(),
        Arc::new(Quiet),
        CancelToken::new(),
    )
    .await;
    (r, enc)
}

fn hash(samples: &[f32]) -> u64 {
    samples.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, v| {
        v.to_bits().to_le_bytes().iter().fold(h, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    })
}

/// 标准预设（默认）导出的 PCM 与 M1 逐位相同。哈希在加预设之前的代码上算出。
#[tokio::test]
async fn standard_preset_export_pcm_is_unchanged_from_m1() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = export(&f, out.path(), ExportSplit::WholeBook).await;
    r.expect("导出");
    let pcm = enc.files.lock().unwrap()[0].clone();
    assert_eq!(
        (pcm.len(), hash(&pcm)),
        (557_760, 4_368_939_203_660_359_564)
    );
}

fn standard_hash(pcm: &[f32]) -> (usize, u64) {
    (pcm.len(), hash(pcm))
}

const M1_WHOLE_BOOK: (usize, u64) = (557_760, 4_368_939_203_660_359_564);

fn rms_db(s: &[f32]) -> f64 {
    let sum: f64 = s.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    10.0 * (sum / s.len() as f64).log10()
}

fn peak_db(s: &[f32]) -> f64 {
    20.0 * f64::from(s.iter().fold(0f32, |m, v| m.max(v.abs()))).log10()
}

fn with_loudness(f: &Fixture, preset: LoudnessPreset) {
    let s = f.project.export_settings().unwrap();
    f.project
        .save_export_settings(ExportSettings {
            loudness: preset,
            ..s
        })
        .unwrap();
}

#[test]
fn default_settings_come_from_the_imported_book() {
    let f = create();
    let s = f.project.export_settings().unwrap();
    let summary = f.project.summary().unwrap();
    assert_eq!(s.loudness, LoudnessPreset::Standard);
    // 码率也按书保存；没保存过时 64 kbps
    assert_eq!(s.bitrate_kbps, 64);
    assert_eq!(s.metadata.title, summary.title);
    assert_eq!(s.metadata.author, summary.author.unwrap_or_default());
    assert_eq!(
        (
            s.metadata.narrator.as_str(),
            s.metadata.year.as_str(),
            s.metadata.genre.as_str(),
            s.metadata.description.as_str()
        ),
        ("", "", "", "")
    );
    // TXT 没有封面
    assert_eq!(s.cover, ExportCoverChoice::NoCover);
    assert_eq!(
        f.project
            .export_cover_path(ExportCoverChoice::Imported)
            .unwrap(),
        None
    );
}

fn sample_metadata() -> ExportMetadata {
    ExportMetadata {
        title: "改过的书名".into(),
        author: "作者甲".into(),
        narrator: "朗读者乙".into(),
        year: "2026".into(),
        genre: "武侠".into(),
        description: "简介。".into(),
    }
}

#[test]
fn settings_round_trip_per_book() {
    let f = create();
    let s = ExportSettings {
        loudness: LoudnessPreset::Acx,
        metadata: sample_metadata(),
        cover: ExportCoverChoice::NoCover,
        bitrate_kbps: 48,
        sample_rate: aw_ffi::ExportSampleRate::Hz44100,
        channels: aw_ffi::ExportChannels::Stereo,
    };
    f.project.save_export_settings(s.clone()).unwrap();
    assert_eq!(f.project.export_settings().unwrap(), s);
    let reopened = aw_ffi::Project::open(f.path.to_string_lossy().into_owned()).unwrap();
    assert_eq!(reopened.export_settings().unwrap(), s);
}

#[test]
fn rejects_invalid_settings() {
    let f = create();
    let base = f.project.export_settings().unwrap();
    let bad_title = ExportSettings {
        metadata: ExportMetadata {
            title: "  ".into(),
            ..sample_metadata()
        },
        ..base.clone()
    };
    assert!(matches!(
        f.project.save_export_settings(bad_title),
        Err(ProjectError::Invalid { .. })
    ));
    // 码率 0 或离谱的值不收
    for kbps in [0, 7, 1000] {
        let bad = ExportSettings {
            bitrate_kbps: kbps,
            ..base.clone()
        };
        assert!(
            matches!(
                f.project.save_export_settings(bad),
                Err(ProjectError::Invalid { .. })
            ),
            "{kbps}"
        );
    }
    // 选了自定义封面但还没有设置图片
    let no_custom = ExportSettings {
        cover: ExportCoverChoice::Custom,
        ..base
    };
    assert!(matches!(
        f.project.save_export_settings(no_custom),
        Err(ProjectError::Invalid { .. })
    ));
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

#[test]
fn custom_cover_is_copied_into_the_project() {
    let f = create();
    let src = f.dir.path().join("封面.png");
    std::fs::write(&src, PNG).unwrap();
    let s = f
        .project
        .set_export_cover_image(src.to_string_lossy().into_owned())
        .unwrap();
    assert_eq!(s.cover, ExportCoverChoice::Custom);
    std::fs::remove_file(&src).unwrap();
    let path = f
        .project
        .export_cover_path(ExportCoverChoice::Custom)
        .unwrap()
        .expect("自定义封面");
    assert_eq!(std::fs::read(&path).unwrap(), PNG);
    assert!(path.starts_with(f.path.to_string_lossy().as_ref()));

    let gif = f.dir.path().join("x.gif");
    std::fs::write(&gif, b"GIF89a....").unwrap();
    assert!(matches!(
        f.project
            .set_export_cover_image(gif.to_string_lossy().into_owned()),
        Err(ProjectError::Invalid { .. })
    ));
}

#[tokio::test]
async fn presets_change_export_loudness_and_standard_stays_m1() {
    let f = create();
    ready_all(&f);
    let pcm_for = |preset| {
        with_loudness(&f, preset);
        let out = tempfile::tempdir().unwrap();
        let f = &f;
        async move {
            let (r, enc) = export(f, out.path(), ExportSplit::WholeBook).await;
            let files = r.expect("导出");
            (enc.files.lock().unwrap()[0].clone(), files)
        }
    };
    let (podcast, _) = pcm_for(LoudnessPreset::Podcast).await;
    let lufs = aw_dsp::measure_lufs(&podcast, common::SR).unwrap();
    assert!((lufs + 16.0).abs() <= 1.0, "播客 {lufs} LUFS");
    let (acx, files) = pcm_for(LoudnessPreset::Acx).await;
    let rms = rms_db(&acx);
    assert!((-23.0..=-18.0).contains(&rms), "ACX RMS {rms}");
    assert!(peak_db(&acx) <= -3.0 + 1e-6);
    // 测试音是纯正弦，句内没有间隙：底噪估计很高，要给警告
    assert!(
        files[0].warnings.iter().any(|w| w.contains("底噪")),
        "{:?}",
        files[0].warnings
    );
    // 换回标准：不能用到上一档的结果
    let (standard, files) = pcm_for(LoudnessPreset::Standard).await;
    assert_eq!(standard_hash(&standard), M1_WHOLE_BOOK);
    assert!(!files[0].warnings.iter().any(|w| w.contains("ACX")));
}

/// M4B 里 Nero chpl 的章节：(起点，100 ns 单位；标题)。
fn m4b_chapters(data: &[u8]) -> Vec<(u64, String)> {
    let at = data
        .windows(4)
        .position(|w| w == b"chpl")
        .expect("没有 chpl");
    let size = u32::from_be_bytes(data[at - 4..at].try_into().unwrap()) as usize;
    let body = &data[at + 4..at - 4 + size];
    let mut off = 9;
    (0..body[8])
        .map(|_| {
            let start = u64::from_be_bytes(body[off..off + 8].try_into().unwrap());
            let len = body[off + 8] as usize;
            let title = String::from_utf8(body[off + 9..off + 9 + len].to_vec()).unwrap();
            off += 9 + len;
            (start, title)
        })
        .collect()
}

#[tokio::test]
async fn m4b_carries_metadata_and_cue_matches_chapters() {
    let f = create();
    ready_all(&f);
    let src = f.dir.path().join("c.png");
    std::fs::write(&src, PNG).unwrap();
    f.project
        .set_export_cover_image(src.to_string_lossy().into_owned())
        .unwrap();
    let s = f.project.export_settings().unwrap();
    f.project
        .save_export_settings(ExportSettings {
            metadata: sample_metadata(),
            ..s
        })
        .unwrap();
    let out = tempfile::tempdir().unwrap();
    let (r, _) = export(&f, out.path(), ExportSplit::WholeBook).await;
    let file = r.expect("导出").remove(0);
    let data = std::fs::read(&file.path).unwrap();
    let has = |needle: &[u8]| data.windows(needle.len()).any(|w| w == needle);
    for text in ["改过的书名", "作者甲", "朗读者乙", "2026", "武侠", "简介。"] {
        assert!(has(text.as_bytes()), "M4B 里没有 {text}");
    }
    for key in [
        b"\xA9wrt", b"\xA9day", b"\xA9gen", b"desc", b"ldes", b"covr",
    ] {
        assert!(has(key), "缺少 {:?}", String::from_utf8_lossy(key));
    }
    assert!(has(PNG));
    let cue_path = file.cue_path.clone().expect("有 cue 表");
    assert!(cue_path.ends_with(".cue.txt"));
    let cue = std::fs::read_to_string(&cue_path).unwrap();
    // 审查 M7：从 M4B 自己的 chpl 读章节起点和标题，与 cue 表逐行比对
    let expected: String = m4b_chapters(&data)
        .iter()
        .map(|(start_100ns, title)| {
            let s = start_100ns / 10_000_000;
            format!(
                "{:02}:{:02}:{:02}\t{title}\n",
                s / 3600,
                s / 60 % 60,
                s % 60
            )
        })
        .collect();
    assert_eq!(cue, expected);
    assert_eq!(file.chapters.len(), 3);
    assert_eq!(cue.lines().count(), 3);
}

#[tokio::test]
async fn per_chapter_export_writes_no_cue() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = export(&f, out.path(), ExportSplit::PerChapter).await;
    let files = r.expect("导出");
    assert!(files.iter().all(|f| f.cue_path.is_none()));
    let names: Vec<String> = std::fs::read_dir(out.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.ends_with(".cue.txt")), "{names:?}");
}

/// 审查 M3：自定义封面只认项目包里的 `export-cover.jpg` / `.png`，设置里写别的名字不当封面用。
#[test]
fn custom_cover_name_must_be_whitelisted() {
    let f = create();
    std::fs::write(f.path.join("export-cover-x.png"), PNG).unwrap();
    let raw = aw_project::Project::open(&f.path).unwrap();
    raw.set_book_setting(
        "export",
        &serde_json::json!({"cover": "custom", "custom_cover": "export-cover-x.png"}),
    )
    .unwrap();
    assert_ne!(
        f.project.export_settings().unwrap().cover,
        ExportCoverChoice::Custom
    );
    assert_eq!(
        f.project
            .export_cover_path(ExportCoverChoice::Custom)
            .unwrap(),
        None
    );
}

/// 审查 M4：单行字段的控制字符换成空格，简介只留换行；年份只收 YYYY / YYYY-MM / YYYY-MM-DD。
#[test]
fn metadata_is_sanitized_and_year_validated() {
    let f = create();
    let base = f.project.export_settings().unwrap();
    let with = |m: ExportMetadata| ExportSettings {
        metadata: m,
        ..base.clone()
    };
    let saved = f
        .project
        .save_export_settings(with(ExportMetadata {
            title: "书\t名\n".into(),
            author: "甲\u{0}乙".into(),
            description: "第一行\r\n第二行\t完".into(),
            year: "2026-05".into(),
            ..sample_metadata()
        }))
        .unwrap();
    assert_eq!(saved.metadata.title, "书 名");
    assert_eq!(saved.metadata.author, "甲 乙");
    assert_eq!(saved.metadata.description, "第一行\n第二行 完");
    assert_eq!(saved.metadata.year, "2026-05");
    for year in ["二〇二六年春", "2026-5", "26", "2026-05-01x"] {
        assert!(
            matches!(
                f.project.save_export_settings(with(ExportMetadata {
                    year: year.into(),
                    ..sample_metadata()
                })),
                Err(ProjectError::Invalid { .. })
            ),
            "{year}"
        );
    }
    for year in ["", "2026", "2026-05-01"] {
        f.project
            .save_export_settings(with(ExportMetadata {
                year: year.into(),
                ..sample_metadata()
            }))
            .unwrap();
    }
}
