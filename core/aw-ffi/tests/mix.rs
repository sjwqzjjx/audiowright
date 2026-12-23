// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;
use aw_ffi::{CancelToken, MixSettings};
use common::{create, narrated, ready_chapter, segment_ids};
use ring::digest::{SHA256, digest};
use std::fs;

fn clip(path: &std::path::Path) -> MixSettings {
    let audio: Vec<u8> = (0..4800)
        .flat_map(|i| [if i % 2 == 0 { 0.2f32 } else { 0.1 }, -0.1])
        .flat_map(f32::to_le_bytes)
        .collect();
    let hash = digest(&SHA256, &audio)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::create_dir_all(path.join("sounds")).unwrap();
    fs::write(path.join(format!("sounds/{hash}.f32")), audio).unwrap();
    MixSettings::new(hash, "开门".into(), "sfx".into(), 4800)
}

#[test]
fn event_extends_tail_and_undo_restores_exact_timeline() {
    let f = create();
    let ch = narrated(&f)[1].id;
    ready_chapter(&f, ch, &[]);
    let p = &f.project;
    let last = *segment_ids(&f, ch).last().unwrap();
    let baseline = p.chapter_timeline(ch).unwrap();
    let mut s = clip(&f.path);
    s.offset_ms = 4000;
    s.free_tail = true;
    let rev = || p.edit_status().unwrap().revision;
    let id = p.save_mix_clip(rev(), None, last, last, s.clone()).unwrap();
    let changed = p.chapter_timeline(ch).unwrap();
    assert_eq!(
        changed.duration_ms,
        changed.entries.last().unwrap().start_ms + 4100
    );
    assert_eq!(p.mix_clips(ch).unwrap()[0].settings, s);
    p.replay_edit(rev(), false).unwrap();
    assert_eq!(p.chapter_timeline(ch).unwrap(), baseline);
    p.replay_edit(rev(), true).unwrap();
    s.gain_db = f32::NAN;
    assert!(
        p.save_mix_clip(rev(), Some(id), last, last, s.clone())
            .is_err()
    );
    s.gain_db = 0.;
    s.fingerprint = "../secret".into();
    assert!(p.save_mix_clip(rev(), Some(id), last, last, s).is_err());
}

#[test]
fn stems_share_origin_and_fingerprint_is_checked_even_after_cached_playback() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let p = &f.project;
    let ids = segment_ids(&f, ch);
    let mut s = clip(&f.path);
    s.range_mode = "range".into();
    s.looping = true;
    s.crossfade_ms = 10;
    p.save_mix_clip(
        p.edit_status().unwrap().revision,
        None,
        ids[0],
        *ids.last().unwrap(),
        s.clone(),
    )
    .unwrap();
    let dest = f.path.parent().unwrap().join("分轨");
    let out = p
        .export_stems(ch, dest.to_str().unwrap().into(), CancelToken::new(), false)
        .unwrap();
    assert!(out.files.len() >= 5);
    let mut total = vec![0f32; out.frames as usize * 2];
    for file in &out.files {
        let mut wav = hound::WavReader::open(dest.join(file)).unwrap();
        assert_eq!(wav.spec().channels, 2);
        assert_eq!(wav.duration() as u64, out.frames);
        for (sum, x) in total.iter_mut().zip(wav.samples::<f32>()) {
            *sum += x.unwrap();
        }
    }
    let start = p.chapter_timeline(ch).unwrap().entries[0].start_ms as usize * 96;
    assert!(total[start] > total[start + 1]);
    assert!(
        p.export_stems(ch, dest.to_str().unwrap().into(), CancelToken::new(), false)
            .is_err()
    );
    fs::write(
        f.path.join(format!("sounds/{}.f32", s.fingerprint)),
        vec![0; 4800 * 8],
    )
    .unwrap();
    let bad = dest.with_extension("bad");
    assert!(
        p.export_stems(ch, bad.to_str().unwrap().into(), CancelToken::new(), false)
            .is_err()
    );
    assert!(!bad.exists());
}

#[test]
fn eight_second_dialogue_edit_stretches_bed_and_preserves_door_sync() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let p = &f.project;
    let ids = segment_ids(&f, ch);
    let last = *ids.last().unwrap();
    let mut rain = clip(&f.path);
    rain.range_mode = "range".into();
    rain.kind = "ambience".into();
    rain.looping = true;
    rain.crossfade_ms = 15;
    rain.duck_db = 4.;
    let rev = || p.edit_status().unwrap().revision;
    p.save_mix_clip(rev(), None, ids[0], last, rain).unwrap();
    let door = clip(&f.path);
    p.save_mix_clip(rev(), None, last, last, door).unwrap();
    let before = p.mix_positions(ch).unwrap();
    let mut samples = common::tone_for(ids[1]);
    let count = samples.len() + 8 * common::SR as usize;
    samples = samples.into_iter().cycle().take(count).collect();
    common::make_ready_with(&f.path, ids[1], 27, &samples);
    let after = p.mix_positions(ch).unwrap();
    assert_eq!(after[0].start_frame, before[0].start_frame);
    assert_eq!(after[0].end_frame - before[0].end_frame, 8 * 48000);
    assert_eq!(after[1].start_frame - before[1].start_frame, 8 * 48000);
    assert_eq!(after[1].end_frame - after[1].start_frame, 4800);
}
