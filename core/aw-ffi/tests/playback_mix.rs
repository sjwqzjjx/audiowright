// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 用合成的左右声道素材验证实际母带播放、等待和帧级定位。
mod common;

use aw_ffi::{BlockState, ChapterStream, MixSettings};
use common::{SR, create, f32le, make_ready, narrated, ready_chapter, segment_ids};
use ring::digest::{SHA256, digest};
use std::{f32::consts::TAU, fs, path::Path};

fn tones(path: &Path, transient: bool) -> MixSettings {
    let pcm: Vec<u8> = (0..48_000)
        .flat_map(|i| {
            if transient && i == 6543 {
                [1., 0.]
            } else {
                let amplitude = if transient { 0.01 } else { 0.15 };
                [440., 880.].map(|hz| amplitude * (TAU * hz * i as f32 / 48_000.).sin())
            }
        })
        .flat_map(f32::to_le_bytes)
        .collect();
    let hash = digest(&SHA256, &pcm)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::create_dir_all(path.join("sounds")).unwrap();
    fs::write(path.join(format!("sounds/{hash}.f32")), pcm).unwrap();
    MixSettings::new(hash, "左右频率".into(), "music".into(), 48_000)
}

fn pull(s: &ChapterStream, start: u64, ms: u32) -> (Vec<f32>, BlockState) {
    let mut pcm = Vec::new();
    loop {
        let b = s.next_block(ms).unwrap();
        assert_eq!((b.sample_rate, b.channels), (48_000, 2));
        assert_eq!(b.start_frame, start + pcm.len() as u64 / 2);
        assert_eq!(b.start_ms, b.start_frame / 48);
        assert_eq!(b.pcm_f32le.len() % 8, 0);
        if b.state != BlockState::Audio {
            assert!(b.pcm_f32le.is_empty());
            return (pcm, b.state);
        }
        assert!((1..=ms as usize * 48).contains(&(b.pcm_f32le.len() / 8)));
        pcm.extend(f32le(&b.pcm_f32le));
        assert_eq!(b.end_ms, (start + pcm.len() as u64 / 2) / 48);
    }
}

#[test]
fn stereo_tail_has_separate_tones_and_muting_restores_legacy_pcm() {
    let f = create();
    let ch = narrated(&f)[1].id;
    ready_chapter(&f, ch, &[]);
    let p = &f.project;
    let last = *segment_ids(&f, ch).last().unwrap();
    let open = || ChapterStream::open(p.clone(), ch, 0).unwrap();
    let legacy = open().next_block(20_000).unwrap();
    assert_eq!((legacy.sample_rate, legacy.channels), (SR, 1));
    let mut clip = tones(&f.path, false);
    clip.offset_ms = 4000;
    clip.free_tail = true;
    let rev = || p.edit_status().unwrap().revision;
    let id = p
        .save_mix_clip(rev(), None, last, last, clip.clone())
        .unwrap();
    let t = p.chapter_timeline(ch).unwrap();
    let (pcm, state) = pull(&open(), 0, 125);
    assert_eq!(state, BlockState::End);
    assert_eq!(pcm.len() as u64 / 96, t.duration_ms);
    assert_eq!(t.duration_ms, t.entries.last().unwrap().start_ms + 5000);
    // 尾音的中间半秒没有人声。对左右声道和单声道折叠分别投影到两条频率。
    let mid = &pcm[pcm.len() - 72_000..pcm.len() - 24_000];
    let amplitude = |l: f64, r: f64, hz: f64| {
        let mut x = 0.;
        let mut y = 0.;
        for (i, frame) in mid.chunks_exact(2).enumerate() {
            let sample = f64::from(frame[0]) * l + f64::from(frame[1]) * r;
            let angle = std::f64::consts::TAU * i as f64 * hz / 48_000.;
            x += sample * angle.cos();
            y += sample * angle.sin();
        }
        x.hypot(y) / 12_000.
    };
    for (l, r, hz, other) in [(1., 0., 440., 880.), (0., 1., 880., 440.)] {
        let main = amplitude(l, r, hz);
        assert!(main > 0.01 && amplitude(l, r, other) < main * 0.001);
        assert!((amplitude(0.5, 0.5, hz) - main * 0.5).abs() < 1e-4);
    }
    let snapshot = open();
    clip.muted = true;
    p.save_mix_clip(rev(), Some(id), last, last, clip).unwrap();
    assert_eq!(open().next_block(20_000).unwrap(), legacy);
    // 已拉取的流保留原混音快照，直到播放器用新流替换。
    assert_eq!(pull(&snapshot, 0, 233).0, pcm);
}

#[test]
fn loop_duck_seek_and_prefix_resume_use_absolute_frames() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let p = &f.project;
    let mut clip = tones(&f.path, true);
    clip.gain_db = 12.;
    clip.range_mode = "range".into();
    clip.looping = true;
    clip.loop_start = 509;
    clip.loop_end = 17_791;
    clip.crossfade_ms = 33;
    clip.duck_db = 12.;
    p.save_mix_clip(
        p.edit_status().unwrap().revision,
        None,
        ids[0],
        *ids.last().unwrap(),
        clip,
    )
    .unwrap();
    let open = |ms| ChapterStream::open(p.clone(), ch, ms).unwrap();
    let stream = open(0);
    let (prefix, state) = pull(&stream, 0, 125);
    assert_eq!(state, BlockState::WaitingForRender { segment_id: ids[2] });
    make_ready(&f.path, ids[2], 0);
    let (rest, state) = pull(&stream, prefix.len() as u64 / 2, 131);
    assert_eq!(state, BlockState::End);
    let (whole, _) = pull(&open(0), 0, 2000);
    assert_eq!(whole.len(), prefix.len() + rest.len());
    assert_eq!(
        whole.len() as u64 / 96,
        p.chapter_timeline(ch).unwrap().duration_ms
    );
    let seek = open(2000);
    assert_eq!(
        f32le(&seek.next_block(73).unwrap().pcm_f32le),
        &whole[192_000..192_000 + 73 * 96]
    );
    assert!(seek.seek_frame(10, 0).is_err());
    let start = p.chapter_timeline(ch).unwrap().entries[0].start_ms as usize * 48;
    let transient = start + 6543;
    // 左侧尖峰后紧接着跳转，覆盖左右联动限幅的释放过程。
    let mut seed = 18_571_u64;
    let random = (0..32).map(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 16) as usize % (whole.len() / 2)
    });
    for frame in [
        transient - 100,
        transient + 37,
        104_927,
        267_793,
        79_033,
        201_325,
        0,
        whole.len() / 2 - 13,
    ]
    .into_iter()
    .chain(random)
    {
        seek.seek_frame(frame as u64, 48_000).unwrap();
        let b = seek.next_block(117).unwrap();
        assert_eq!(b.start_frame, frame as u64);
        let got = f32le(&b.pcm_f32le);
        assert_eq!(got.len(), (117 * 96).min(whole.len() - 2 * frame));
        let max_error = got
            .iter()
            .zip(&whole[2 * frame..])
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max);
        assert!(max_error < 1e-5, "跳转到 {frame} 的最大偏差为 {max_error}");
    }
    seek.seek_frame(22_223, 24_000).unwrap();
    assert_eq!(seek.next_block(125).unwrap().start_frame, 44_446);
}

#[test]
fn empty_mixed_prefix_waits_and_starts_at_zero() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[0]);
    let first = segment_ids(&f, ch)[0];
    let p = &f.project;
    p.save_mix_clip(
        p.edit_status().unwrap().revision,
        None,
        first,
        first,
        tones(&f.path, false),
    )
    .unwrap();
    let stream = ChapterStream::open(p.clone(), ch, 0).unwrap();
    let (pcm, state) = pull(&stream, 0, 125);
    assert!(pcm.is_empty());
    assert_eq!(state, BlockState::WaitingForRender { segment_id: first });
    make_ready(&f.path, first, 0);
    let (pcm, state) = pull(&stream, 0, 125);
    assert_eq!(state, BlockState::End);
    let fresh = ChapterStream::open(p.clone(), ch, 0).unwrap();
    assert_eq!(pcm, pull(&fresh, 0, 2000).0);
}
