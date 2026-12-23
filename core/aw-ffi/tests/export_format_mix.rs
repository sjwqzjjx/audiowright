// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 混音版的输出格式：立体声声像、各版本时间轴、响度以人声为准。

mod common;
mod export_format_common;

use aw_ffi::{
    CancelToken, ExportChannels, ExportError, ExportOptions, ExportSampleRate, ExportSplit,
    ExportedFile, LoudnessPreset,
};
use common::{Fixture, create, f32le, narrated, segment_ids};
use export_format_common::{FakeEncoder, Quiet, ready, rms_db, run, set_format};
use std::sync::Arc;

fn stereo_event(f: &Fixture) -> String {
    use ring::digest::{SHA256, digest};
    let samples = (0..96017)
        .flat_map(|i| {
            let t = std::f64::consts::TAU * i as f64 / 48000.;
            [
                0.22 * (440. * t).sin() as f32,
                0.22 * (880. * t).sin() as f32,
            ]
        })
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let hash = digest(&SHA256, &samples)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let root = f.path.join("sounds");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(format!("{hash}.f32")), samples).unwrap();
    let first = narrated(f)[0].id;
    let last = *segment_ids(f, first).last().unwrap();
    let mut clip = aw_ffi::MixSettings::new(hash.clone(), "左右声道".into(), "music".into(), 96017);
    clip.offset_ms = 4000;
    clip.free_tail = true;
    f.project
        .save_mix_clip(
            f.project.edit_status().unwrap().revision,
            None,
            last,
            last,
            clip,
        )
        .unwrap();
    hash
}

fn amplitude(pcm: &[f32], rate: u32, channels: usize, ch: usize, freq: f64) -> f64 {
    let mut a = 0.;
    let mut b = 0.;
    for (i, frame) in pcm.chunks_exact(channels).enumerate() {
        let (sin, cos) = (std::f64::consts::TAU * freq * i as f64 / rate as f64).sin_cos();
        a += sin * f64::from(frame[ch]);
        b += cos * f64::from(frame[ch]);
    }
    2. * a.hypot(b) * channels as f64 / pcm.len() as f64
}

async fn versions(
    f: &Fixture,
    dir: &tempfile::TempDir,
    enc: Arc<FakeEncoder>,
    mix: bool,
    voice: bool,
) -> Result<Vec<ExportedFile>, ExportError> {
    let opts = ExportOptions {
        split: ExportSplit::WholeBook,
        volume_ids: None,
        out_dir: dir.path().to_string_lossy().into_owned(),
        bitrate_kbps: 128,
        srt: true,
        accept_mix_issues: false,
    };
    f.project
        .clone()
        .export_versions(opts, mix, voice, enc, Arc::new(Quiet), CancelToken::new())
        .await
}

#[tokio::test]
async fn stereo_versions_preserve_tails_chapters_and_independent_levels() {
    let f = create();
    ready(&f);
    stereo_event(&f);
    set_format(
        &f,
        ExportSampleRate::Hz44100,
        ExportChannels::Stereo,
        LoudnessPreset::Podcast,
    );
    let dir = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder::default());
    let files = versions(&f, &dir, enc.clone(), true, true).await.unwrap();
    assert_eq!(files.len(), 2);
    let (mix, voice) = (&files[0], &files[1]);
    assert!(mix.path.contains("混音") && voice.path.contains("纯人声"));
    assert_eq!(mix.chapters, voice.chapters);
    assert_eq!(mix.project_frames, voice.project_frames);
    assert_eq!(mix.output_frames, voice.output_frames);
    assert_eq!(
        std::fs::read(mix.srt_path.as_ref().unwrap()).unwrap(),
        std::fs::read(voice.srt_path.as_ref().unwrap()).unwrap()
    );
    let captured = enc.files.lock().unwrap();
    let end = aw_dsp::resampled_len(mix.chapters[1].start_frame, 48000, 44100) as usize * 2;
    for (i, pcm) in captured.iter().enumerate() {
        assert_eq!(pcm.len() as u64, 2 * mix.output_frames);
        let mut bus = aw_dsp::BusMeter::new(44100, 2).unwrap();
        bus.feed(&pcm[..end]).unwrap();
        let levels = bus.levels().unwrap();
        assert!((levels.lufs + 16.).abs() < 0.35, "{levels:?}");
        assert!(bus.true_peak_db().unwrap() <= -1.);
        let tail = &pcm[end - 2 * 55125..end - 2 * 11025];
        if i == 0 {
            for (ch, hz, other) in [(0, 440., 880.), (1, 880., 440.)] {
                assert!(amplitude(tail, 44100, 2, ch, hz) > 0.03);
                assert!(amplitude(tail, 44100, 2, ch, other) < 0.001);
            }
        } else {
            assert!(tail.iter().all(|&x| x == 0.));
            assert!(pcm.chunks_exact(2).all(|p| p[0] == p[1]));
        }
    }
}

#[tokio::test]
async fn stereo_folds_to_mono_and_legacy_books_do_not_duplicate() {
    let f = create();
    ready(&f);
    let dir = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder::default());
    assert_eq!(
        versions(&f, &dir, enc.clone(), true, true)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(versions(&f, &dir, enc.clone(), false, false).await.is_err());
    let hash = stereo_event(&f);
    let result = run(&f).await;
    let end = aw_dsp::resampled_len(result.file.chapters[1].start_frame, 48000, 24000) as usize;
    {
        let captured = result.enc.files.lock().unwrap();
        let tail = &captured[0][end - 30000..end - 6000];
        for hz in [440., 880.] {
            assert!(amplitude(tail, 24000, 1, 0, hz) > 0.025);
        }
    }
    let voice = versions(&f, &dir, enc.clone(), false, true).await.unwrap();
    assert_eq!(voice[0].chapters, result.file.chapters);
    assert_eq!(voice[0].output_frames, result.file.output_frames);
    std::fs::remove_file(f.path.join(format!("sounds/{hash}.f32"))).unwrap();
    let before = std::fs::read_dir(dir.path()).unwrap().count();
    match versions(&f, &dir, enc.clone(), true, true).await {
        Err(ExportError::MixIssues { message, issues }) => {
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].kind, aw_ffi::MixIssueKind::MissingSound);
            assert!(issues[0].message.contains("左右声道"), "{message}");
        }
        other => panic!("缺素材应先让用户决定：{other:?}"),
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
    // 纯人声不需要素材，时间轴与完整混音一致。
    let recovered = versions(&f, &dir, enc.clone(), false, true).await.unwrap();
    assert_eq!(recovered[0].output_frames, result.file.output_frames);
    let options = ExportOptions {
        split: ExportSplit::WholeBook,
        volume_ids: None,
        out_dir: dir.path().to_string_lossy().into_owned(),
        bitrate_kbps: 128,
        srt: false,
        accept_mix_issues: true,
    };
    let accepted = f
        .project
        .clone()
        .export_versions(
            options,
            true,
            false,
            enc,
            Arc::new(Quiet),
            CancelToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(accepted[0].output_frames, result.file.output_frames);
    assert!(accepted[0].warnings.iter().any(|w| w.contains("左右声道")));
}

#[tokio::test]
async fn mixed_playback_and_frame_seeks_match_export_even_after_limiting() {
    use aw_ffi::ChapterStream;
    let f = create();
    ready(&f);
    stereo_event(&f);
    let ch = narrated(&f)[0].id;
    let p = &f.project;
    let mut event = p.mix_clips(ch).unwrap().remove(0);
    let anchor = event.first.unwrap();
    event.settings.offset_ms = 0;
    event.settings.gain_db = 12.;
    event.settings.duck_db = 12.;
    event.settings.looping = true;
    event.settings.loop_end = 12013;
    event.settings.crossfade_ms = 20;
    event.settings.range_mode = "fixed".into();
    event.settings.duration_ms = 2713;
    let update = |e: &aw_ffi::MixClip| {
        p.save_mix_clip(
            p.edit_status().unwrap().revision,
            Some(e.id),
            anchor,
            anchor,
            e.settings.clone(),
        )
        .unwrap()
    };
    update(&event);
    set_format(
        &f,
        ExportSampleRate::Hz48000,
        ExportChannels::Stereo,
        LoudnessPreset::Standard,
    );
    let reference = run(&f).await;
    let end = reference.file.chapters[1].start_frame;
    let stream = ChapterStream::open(p.clone(), ch, 0).unwrap();
    let pcm = reference.enc.files.lock().unwrap()[0][..end as usize * 2].to_vec();
    for pos in [
        0,
        321,
        end - 13,
        end - 50001,
        end - 86512,
        5000,
        end - 11007,
        0,
    ] {
        stream.seek_frame(pos, 48000).unwrap();
        let block = stream.next_block(137).unwrap();
        assert_eq!((block.channels, block.start_frame), (2, pos));
        let actual = f32le(&block.pcm_f32le);
        let n = (end - pos).min(137 * 48) as usize * 2;
        assert_eq!(actual.len(), n);
        let offset = pos as usize * 2;
        assert!(
            actual
                .iter()
                .zip(&pcm[offset..offset + n])
                .all(|(a, b)| (a - b).abs() < 1e-6),
            "跳转到第 {pos} 帧"
        );
    }
    event.settings.gain_db = -17.;
    update(&event);
    // 章增益以人声为准：调配乐音量不改变人声大小，不用重测，试听与导出始终一致。
    let fresh = run(&f).await;
    let edited = ChapterStream::open(p.clone(), ch, 0).unwrap();
    let block = f32le(&edited.next_block(1800).unwrap().pcm_f32le);
    assert_eq!(block, fresh.enc.files.lock().unwrap()[0][..block.len()]);
    let voice = |x: &[f32]| x.chunks_exact(2).map(|p| p[0]).collect::<Vec<_>>();
    let before_music = 1500 * 48 * 2;
    assert_eq!(voice(&block[..before_music]), voice(&pcm[..before_music]));
}

/// I3：标准响度下，有无音轨、单声道还是立体声，成品里人声每声道的响度都一样。
#[tokio::test]
async fn standard_voice_level_is_the_same_with_and_without_tracks() {
    let f = create();
    ready(&f);
    let mut levels = Vec::new();
    for tracks in [false, true] {
        if tracks {
            stereo_event(&f);
        }
        for channels in [ExportChannels::Mono, ExportChannels::Stereo] {
            let count = if channels == ExportChannels::Mono {
                1
            } else {
                2
            };
            set_format(
                &f,
                ExportSampleRate::Hz48000,
                channels,
                LoudnessPreset::Standard,
            );
            let out = run(&f).await;
            // 第二章没有音轨，但有音轨的书整本走混音总线。
            let from = out.file.chapters[1].start_frame as usize * count;
            let to = out.file.chapters[2].start_frame as usize * count;
            let pcm = out.enc.files.lock().unwrap()[0][from..to].to_vec();
            let left: Vec<f32> = pcm.iter().step_by(count).copied().collect();
            levels.push(rms_db(&left));
        }
    }
    println!("人声每声道 RMS：{levels:?}");
    assert!(
        levels.iter().all(|l| (l - levels[0]).abs() < 0.05),
        "{levels:?}"
    );
}
