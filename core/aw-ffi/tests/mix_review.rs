// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 音频引擎评审问题的回归：锚点句不在场、前缀接缝、人声响度口径、循环尾音、闪避收尾、缺素材、重复导入。

mod common;

use aw_ffi::{BlockState, CancelToken, ChapterStream, MixIssueKind, MixSettings, StreamOptions};
use common::{
    Fixture, SR, create, create_with, f32le, make_ready, make_ready_with, narrated, ready_chapter,
    segment_ids,
};
use ring::digest::{SHA256, digest};
use std::fs;

fn asset(f: &Fixture, pcm: &[f32]) -> MixSettings {
    let bytes: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
    let hash: String = digest(&SHA256, &bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    fs::create_dir_all(f.path.join("sounds")).unwrap();
    fs::write(f.path.join(format!("sounds/{hash}.f32")), bytes).unwrap();
    MixSettings::new(hash, "雨声".into(), "music".into(), pcm.len() as i64 / 2)
}

/// 左右反相的素材：左减右就只剩素材，人声完全抵消。
fn anti(frames: usize, value: impl Fn(usize) -> f32) -> Vec<f32> {
    (0..frames).flat_map(|i| [value(i), -value(i)]).collect()
}

fn side(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks_exact(2).map(|p| (p[0] - p[1]) / 2.).collect()
}

fn mid(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks_exact(2).map(|p| (p[0] + p[1]) / 2.).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0., |m, v| m.max(v.abs()))
}

fn rms_db(x: &[f32]) -> f64 {
    let power = x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64;
    10. * power.log10()
}

fn save(f: &Fixture, first: i64, last: i64, s: &MixSettings) -> i64 {
    let rev = f.project.edit_status().unwrap().revision;
    f.project
        .save_mix_clip(rev, None, first, last, s.clone())
        .unwrap()
}

fn open(f: &Fixture, ch: i64) -> std::sync::Arc<ChapterStream> {
    let opts = StreamOptions { skip_failed: true };
    ChapterStream::open_with(f.project.clone(), ch, 0, opts).unwrap()
}

fn pull(s: &ChapterStream) -> (Vec<f32>, BlockState) {
    let mut pcm = Vec::new();
    loop {
        let b = s.next_block(2000).unwrap();
        if b.state != BlockState::Audio {
            return (pcm, b.state);
        }
        pcm.extend(f32le(&b.pcm_f32le));
    }
}

fn blank(f: &Fixture, id: i64) {
    let p = aw_project::Project::open(&f.path).unwrap();
    p.set_spoken_text(id, "").unwrap();
    let info = aw_project::ReadyInfo {
        render_key: None,
        model_id: None,
        model_profile: None,
        duration_ms: 0,
    };
    let rev = p.candidate(id).unwrap().rev;
    assert!(p.mark_ready(id, rev, &info).unwrap());
}

fn fail(f: &Fixture, id: i64) {
    let p = aw_project::Project::open(&f.path).unwrap();
    let rev = p.candidate(id).unwrap().rev;
    p.mark_failed(id, rev, "x").unwrap();
}

/// S1：场景末句、起始句清空朗读稿或合成失败，配乐仍铺满其余在场的句子。
#[test]
fn bed_survives_blank_or_failed_anchor_sentences() {
    for (blanked, index) in [(true, 2), (true, 1), (false, 2), (false, 1)] {
        let f = create();
        let ch = narrated(&f)[1].id;
        ready_chapter(&f, ch, &[]);
        let ids = segment_ids(&f, ch);
        for mode in ["scene", "range"] {
            let mut s = asset(&f, &anti(4800, |_| 0.05));
            s.range_mode = mode.into();
            s.looping = true;
            save(&f, ids[1], ids[2], &s);
        }
        if blanked {
            blank(&f, ids[index]);
        } else {
            fail(&f, ids[index]);
        }
        let stream = open(&f, ch);
        let (pcm, state) = pull(&stream);
        assert_eq!(state, BlockState::End);
        assert!(stream.mix_issues().unwrap().is_empty());
        let line = f
            .project
            .chapter_timeline_with(ch, StreamOptions { skip_failed: true })
            .unwrap();
        let kept = line
            .entries
            .iter()
            .find(|e| e.segment_id == ids[3 - index])
            .unwrap();
        let s = side(&pcm);
        let at = |ms: u64| ms as usize * 48;
        let inside = &s[at(kept.start_ms) + 48..at(kept.end_ms) - 48];
        assert!(inside.iter().all(|v| v.abs() > 0.05), "第 {index} 句缺席");
        assert!(peak(&s[..at(kept.start_ms) - 48]) < 1e-6);
        assert!(peak(&s[at(kept.end_ms) + 48..]) < 1e-6);
        if blanked {
            assert_eq!(f.project.mix_positions(ch).unwrap().len(), 2);
        }
    }
}

/// S1：拟声句清空朗读稿、换成音效，即使在章末也要响在原来的位置。
#[test]
fn one_shot_on_a_blank_last_sentence_plays_after_the_previous_one() {
    let f = create();
    let ch = narrated(&f)[1].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let mut s = asset(&f, &anti(4800, |_| 0.05));
    s.free_tail = true;
    save(&f, ids[2], ids[2], &s);
    blank(&f, ids[2]);
    let end = f.project.chapter_timeline(ch).unwrap().entries[1].end_ms;
    let at = f.project.mix_positions(ch).unwrap();
    assert_eq!(at[0].start_frame / 48, end);
    assert!(f.project.mix_issues(ch).unwrap().is_empty());
}

/// S1：确实无处可放时，界面、分轨都明确列出，不静默丢。
#[test]
fn unplaceable_tracks_are_listed_before_delivery() {
    let f = create();
    let ch = narrated(&f)[1].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let mut s = asset(&f, &anti(4800, |_| 0.05));
    s.range_mode = "range".into();
    let gone = save(&f, ids[2], ids[2], &s);
    s.range_mode = "once".into();
    s.offset_ms = 60_000;
    let late = save(&f, ids[1], ids[1], &s);
    blank(&f, ids[2]);
    let issues = f.project.mix_issues(ch).unwrap();
    assert_eq!(
        issues.iter().map(|i| i.clip_id).collect::<Vec<_>>(),
        [gone, late]
    );
    assert!(issues.iter().all(|i| i.kind == MixIssueKind::NoPlace));
    assert!(issues.iter().all(|i| i.message.contains("雨声")));
    let dest = f.path.parent().unwrap().join("分轨");
    let stems = |accept| {
        f.project.export_stems(
            ch,
            dest.to_str().unwrap().into(),
            CancelToken::new(),
            accept,
        )
    };
    assert!(format!("{}", stems(false).err().unwrap()).contains("雨声"));
    assert!(!dest.exists());
    stems(true).unwrap();
    let manifest = fs::read_to_string(dest.join("manifest.json")).unwrap();
    assert!(manifest.contains("范围内没有可朗读的句子"), "{manifest}");
}

/// 缺素材：只静音那一轨，人声和其他轨照常；补回来后恢复。
#[test]
fn missing_sound_is_silenced_and_reported_while_voice_plays() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let (voice, _) = pull(&open(&f, ch));
    let mut lost = asset(&f, &anti(4800, |_| 0.05));
    lost.range_mode = "chapter".into();
    lost.looping = true;
    let path = f.path.join(format!("sounds/{}.f32", lost.fingerprint));
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    save(&f, ids[0], ids[0], &lost);
    let stream = open(&f, ch);
    let issues = stream.mix_issues().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].kind, MixIssueKind::MissingSound);
    let (pcm, state) = pull(&stream);
    assert_eq!(state, BlockState::End);
    assert_eq!(pcm.len(), voice.len() * 4, "48 kHz 双声道");
    assert_eq!(peak(&side(&pcm)), 0.);
    assert!((rms_db(&mid(&pcm)) - rms_db(&voice)).abs() < 0.05);
    let kept = asset(&f, &anti(4900, |_| 0.02));
    save(&f, ids[0], ids[0], &kept);
    assert!(peak(&side(&pull(&open(&f, ch)).0)) > 0.02);
    fs::write(&path, bytes).unwrap();
    assert!(open(&f, ch).mix_issues().unwrap().is_empty());
}

/// 人声还没生成时也要列出缺的素材；素材在的音轨不报。
#[test]
fn missing_sound_is_listed_before_any_voice_is_ready() {
    let f = create();
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    let lost = asset(&f, &anti(4800, |_| 0.05));
    let kept = asset(&f, &anti(4900, |_| 0.02));
    fs::remove_file(f.path.join(format!("sounds/{}.f32", lost.fingerprint))).unwrap();
    let id = save(&f, ids[0], ids[0], &lost);
    save(&f, ids[0], ids[0], &kept);
    let issues = f.project.mix_issues(ch).unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(
        (issues[0].clip_id, issues[0].kind),
        (id, MixIssueKind::MissingSound)
    );
}

/// I2：带淡出的循环配乐在前缀末尾不淡出，拼接后与整章逐样本一致。
#[test]
fn resumed_prefix_matches_whole_chapter_across_every_seam() {
    let f = create();
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    ready_chapter(&f, ch, &(1..ids.len()).collect::<Vec<_>>());
    let mut s = asset(&f, &anti(48_000 * 3, |i| 0.1 * (i as f32 * 0.0576).sin()));
    s.range_mode = "scene".into();
    s.looping = true;
    s.fade_in_ms = 350;
    s.fade_out_ms = 600;
    s.crossfade_ms = 80;
    s.duck_db = 12.;
    save(&f, ids[0], ids[0], &s);
    let stream = open(&f, ch);
    let mut pcm = Vec::new();
    let mut seams = Vec::new();
    for &id in &ids[1..] {
        let (part, state) = pull(&stream);
        assert!(matches!(state, BlockState::WaitingForRender { .. }) || part.is_empty());
        pcm.extend(part);
        seams.push(pcm.len() / 2);
        make_ready(&f.path, id, 0);
    }
    let (part, state) = pull(&stream);
    assert_eq!(state, BlockState::End);
    pcm.extend(part);
    let (whole, _) = pull(&open(&f, ch));
    assert_eq!(pcm.len(), whole.len());
    // 章增益随就绪内容缓慢收敛，用人声扣掉增益差后再比配乐。
    let (a, b) = (side(&pcm), side(&whole));
    let end = f.project.chapter_timeline(ch).unwrap();
    let last = end.entries.last().unwrap().start_ms as usize * 48;
    for seam in seams.into_iter().filter(|&s| s > 0 && s < last) {
        for lo in [seam - 4800, seam] {
            let hi = lo + 4800;
            let g = a[lo..hi]
                .iter()
                .zip(&b[lo..hi])
                .map(|(x, y)| x * y)
                .sum::<f32>()
                / b[lo..hi].iter().map(|y| y * y).sum::<f32>();
            assert!((0.7..1.4).contains(&g), "接缝 {seam} 附近配乐变成 {g} 倍");
            let error = a[lo..hi]
                .iter()
                .zip(&b[lo..hi])
                .map(|(x, y)| (x - g * y).abs())
                .fold(0., f32::max);
            assert!(error < 1.5e-3, "接缝 {seam} 附近最大偏差 {error}");
        }
    }
}

/// I2：人声很轻、句增益和章增益都到上限时，前缀与整章增益相同，接缝处应逐样本一致。
#[test]
fn seam_is_sample_exact_when_loudness_does_not_move() {
    let f = create();
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    let tone: Vec<f32> = (0..SR as usize)
        .map(|i| 0.005 * (i as f32 * 0.08).sin())
        .collect();
    let ready = |id| make_ready_with(&f.path, id, 0, &tone);
    ids[..3].iter().for_each(|&id| ready(id));
    let mut s = asset(&f, &anti(48_000, |i| 0.02 * (i as f32 * 0.0576).sin()));
    s.range_mode = "chapter".into();
    s.looping = true;
    s.fade_out_ms = 600;
    s.crossfade_ms = 80;
    save(&f, ids[0], ids[0], &s);
    let stream = open(&f, ch);
    let (prefix, _) = pull(&stream);
    ids[3..].iter().for_each(|&id| ready(id));
    let (rest, _) = pull(&stream);
    let (whole, _) = pull(&open(&f, ch));
    let seam = prefix.len();
    let all = [prefix, rest].concat();
    let error = |r: std::ops::Range<usize>| {
        all[r.clone()]
            .iter()
            .zip(&whole[r])
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max)
    };
    let e = error(seam - 57_600..seam + 57_600);
    println!("接缝前后 600 ms 最大偏差 {e:e}");
    assert!(e < 1e-6, "{e}");
}

/// I2：接缝处才得知的音轨（负偏移，本该早就响着）在 50 ms 内渐入，不突然出现。
#[test]
fn late_track_fades_in_across_the_seam() {
    let f = create();
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    ids[..3].iter().for_each(|&id| make_ready(&f.path, id, 0));
    let mut s = asset(&f, &anti(48_000 * 10, |_| 0.05));
    s.offset_ms = -1000;
    save(&f, ids[3], ids[3], &s);
    let stream = open(&f, ch);
    let (prefix, _) = pull(&stream);
    assert_eq!(peak(&side(&prefix)), 0.);
    ids[3..].iter().for_each(|&id| make_ready(&f.path, id, 0));
    let x = side(&pull(&stream).0);
    let full = x[2400 + 100];
    assert!(full > 0.01, "音轨应当已经在响");
    assert!(x[0].abs() < full * 0.01, "接缝处突然出现 {}", x[0]);
    assert!((x[1200] / full - 0.5).abs() < 0.05, "过渡中点 {}", x[1200]);
    let step = x[..4800]
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0., f32::max);
    assert!(step < full * 0.01, "相邻样本跳 {step}");
}

/// 播放途中素材读不出：这条静音，随后进问题清单，人声照常到章末。
#[test]
fn sound_lost_during_playback_is_reported() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let mut s = asset(&f, &anti(48_000, |_| 0.05));
    s.range_mode = "chapter".into();
    s.looping = true;
    let id = save(&f, ids[0], ids[0], &s);
    let stream = open(&f, ch);
    stream.next_block(200).unwrap();
    assert!(stream.mix_issues().unwrap().is_empty());
    let path = f.path.join(format!("sounds/{}.f32", s.fingerprint));
    fs::write(&path, [0; 8]).unwrap();
    let (pcm, state) = pull(&stream);
    assert_eq!(state, BlockState::End);
    assert!(peak(&mid(&pcm)) > 0.01);
    assert_eq!(peak(&side(&pcm)[24_000..]), 0.);
    let issues = stream.mix_issues().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(
        (issues[0].clip_id, issues[0].kind),
        (id, MixIssueKind::MissingSound)
    );
}

/// 长循环打开自然尾音：不为放完这一圈把整章拉长，只留一小段尾音，衔接处和终点都不突变。
#[test]
fn free_tail_of_a_long_loop_stays_short() {
    const SEC: usize = 48_000;
    // (循环区秒数, 之后的尾段秒数, 应当多出的秒数)
    for (region, tail, extra) in [(30, 0, 5), (30, 1, 1), (30, 12, 5)] {
        let f = create();
        let ch = narrated(&f)[1].id;
        ready_chapter(&f, ch, &[]);
        let voice = f.project.chapter_timeline(ch).unwrap().duration_ms as usize * 48;
        let ids = segment_ids(&f, ch);
        // 循环区电平 0.1，尾段从 0.05 衰减到 0。
        let level = move |i: usize| match i.checked_sub(region * SEC) {
            None => 0.1,
            Some(j) => 0.05 * (1. - j as f32 / (tail * SEC) as f32),
        };
        let mut s = asset(&f, &anti((region + tail) * SEC, level));
        s.range_mode = "chapter".into();
        s.looping = true;
        s.free_tail = true;
        s.loop_end = if tail == 0 { 0 } else { (region * SEC) as u64 };
        save(&f, ids[0], ids[0], &s);
        let x = side(&pull(&open(&f, ch)).0);
        assert!(
            x.len().abs_diff(voice + extra * SEC) <= 48,
            "{region}+{tail}：{}",
            x.len()
        );
        let full = x[voice - 100];
        let start = f.project.mix_positions(ch).unwrap()[0].start_frame as usize;
        let step = x[start + 100..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0., f32::max);
        assert!(step < full * 0.002, "{region}+{tail}：相邻样本跳 {step}");
        assert!(x[x.len() - 1].abs() < full * 0.001, "终点硬切");
        if tail > 0 {
            let at = voice + SEC / 5;
            let want =
                level(region * SEC + SEC / 5) / 0.1 * if tail > 5 { 1. - 0.2 / 5. } else { 1. };
            assert!(
                (x[at] / full - want).abs() < 0.01,
                "尾段内容不对 {}",
                x[at] / full
            );
        }
    }
}

/// I3：加一条听不见的音轨，人声每声道与单声道旧路径一样响；再响的配乐也不压低人声。
#[test]
fn adding_a_track_does_not_change_voice_level() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let (voice, _) = pull(&open(&f, ch));
    let base = rms_db(&voice);
    for amplitude in [1e-6, 0.1] {
        let mut s = asset(&f, &anti(4800, |i| amplitude * (i as f32 * 0.3).sin()));
        s.range_mode = "chapter".into();
        s.looping = true;
        save(&f, ids[0], ids[0], &s);
        let (pcm, _) = pull(&open(&f, ch));
        let level = rms_db(&mid(&pcm));
        assert!((level - base).abs() < 0.05, "{base:.2} → {level:.2} dB");
    }
}

/// M1：循环播完最后一圈接着放自然尾音，终点不硬切。
#[test]
fn loop_with_free_tail_plays_the_natural_decay() {
    let f = create();
    let ch = narrated(&f)[1].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let decay = |i: usize| match i {
        0..24_000 => 0.1,
        _ => 0.1 * (1. - (i - 24_000) as f32 / 24_000.),
    };
    let mut s = asset(&f, &anti(48_000, decay));
    s.range_mode = "fixed".into();
    s.duration_ms = 1500;
    s.looping = true;
    s.loop_end = 24_000;
    s.crossfade_ms = 80;
    s.free_tail = true;
    save(&f, ids[0], ids[0], &s);
    let pos = f.project.mix_positions(ch).unwrap();
    let x = side(&pull(&open(&f, ch)).0);
    let (start, end) = (pos[0].start_frame as usize, pos[0].end_frame as usize);
    assert!(end - start >= 72_000 + 24_000);
    let level = x[start + 100];
    assert!(
        x[start + 100..end - 24_000]
            .iter()
            .all(|v| (v - level).abs() < 1e-4)
    );
    assert!((x[end - 12_000] - level / 2.).abs() < level * 0.01);
    assert!(x[end - 1].abs() < 1e-4);
}

/// M2：自由尾音越过章尾时闪避按释放曲线回来，10 ms 内没有台阶。
#[test]
fn ducking_releases_smoothly_past_the_chapter_end() {
    for (release, hold) in [(400, 180), (3000, 180), (400, 2000)] {
        let f = create();
        let ch = narrated(&f)[1].id;
        ready_chapter(&f, ch, &[]);
        let last = *segment_ids(&f, ch).last().unwrap();
        let mut s = asset(&f, &anti(48_000 * 8, |_| 0.1));
        s.free_tail = true;
        s.duck_db = 12.;
        s.release_ms = release;
        s.hold_ms = hold;
        save(&f, last, last, &s);
        let x = side(&pull(&open(&f, ch)).0);
        let start = f.project.mix_positions(ch).unwrap()[0].start_frame as usize;
        let jump = x[start + 9600..x.len()]
            .windows(481)
            .map(|w| 20. * (w[480] / w[0]).log10().abs())
            .fold(0., f32::max);
        assert!(
            jump < 1.3,
            "release={release} hold={hold}：10 ms 内跳 {jump} dB"
        );
        assert!(x[x.len() - 1] / x[start + 9600] > 3.9, "最终应完全释放");
    }
}

/// M3：同名同内容的素材被改名覆盖，正在播放的流不中断；内容真的被改写才静音。
#[test]
fn republishing_the_same_sound_does_not_interrupt_playback() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let mut s = asset(&f, &anti(4800, |_| 0.05));
    s.range_mode = "chapter".into();
    s.looping = true;
    save(&f, ids[0], ids[0], &s);
    let path = f.path.join(format!("sounds/{}.f32", s.fingerprint));
    let stream = open(&f, ch);
    let next = || side(&f32le(&stream.next_block(500).unwrap().pcm_f32le));
    (0..4).for_each(|_| drop(next()));
    let copy = path.with_extension("tmp");
    fs::write(&copy, fs::read(&path).unwrap()).unwrap();
    fs::rename(&copy, &path).unwrap();
    for _ in 0..4 {
        assert!(next().iter().all(|v| *v > 0.04));
    }
}

fn long_book(sentences: usize) -> Fixture {
    let body: String = (0..sentences)
        .map(|i| format!("第{i}句。"))
        .collect::<Vec<_>>()
        .chunks(20)
        .map(|c| format!("\u{3000}\u{3000}{}\n", c.concat()))
        .collect();
    create_with(
        &format!("书\n第一章 长\n{body}"),
        aw_project::Structure::Volumes,
    )
}

fn voice_tone(level: f32) -> Vec<f32> {
    (0..72_000)
        .map(|i| level * (i as f32 * 0.08).sin())
        .collect()
}

/// I1：有配乐时每补一句的开销与新增内容成比例；长章首次打开很快，之后收敛到整章精确增益。
#[test]
fn mixed_prefix_cost_does_not_grow_and_long_chapter_opens_at_once() {
    let mut cost = Vec::new();
    let tone_len = voice_tone(0.3).len() as u64;
    for sentences in [50, 100, 200] {
        let f = long_book(sentences);
        let ch = narrated(&f)[0].id;
        let ids = segment_ids(&f, ch);
        let mut s = asset(&f, &anti(48_000, |_| 0.05));
        s.range_mode = "scene".into();
        s.looping = true;
        s.duck_db = 12.;
        save(&f, ids[0], ids[0], &s);
        let tone = voice_tone(0.3);
        let half = ids.len() - 6;
        for &id in &ids[..half] {
            make_ready_with(&f.path, id, 0, &tone);
        }
        let stream = open(&f, ch);
        pull(&stream);
        let mut spent = Vec::new();
        let mut decoded = Vec::new();
        for &id in &ids[half..] {
            make_ready_with(&f.path, id, 0, &tone);
            let (t, read) = (std::time::Instant::now(), aw_dsp::decoded_samples());
            pull(&stream);
            spent.push(t.elapsed());
            decoded.push(aw_dsp::decoded_samples() - read);
        }
        spent.sort();
        println!(
            "前缀 {} 秒：每补一句 {:?}",
            ids.len() * 3,
            spent[spent.len() / 2]
        );
        cost.push(decoded.into_iter().max().unwrap());
        for round in ["首次", "再次"] {
            let t = std::time::Instant::now();
            open(&f, ch).next_block(2000).unwrap();
            println!("整章 {} 秒{round}打开 {:?}", ids.len() * 3, t.elapsed());
        }
    }
    // 新句要分析、测响度、播放，再加接缝处预热，几遍就够；重测前缀至少多出几十句。
    println!("每补一句最多解码样本数 {cost:?}");
    assert!(cost.iter().all(|&n| n > 0 && n <= 6 * tone_len), "{cost:?}");
}

/// I1：重开 App 后第一次打开 10 分钟的配乐长章（句级分析也没有缓存）不用等整章实测。
#[test]
fn cold_long_chapter_with_music_opens_without_full_measurement() {
    let f = long_book(200);
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    let tone = voice_tone(0.3);
    for &id in &ids {
        make_ready_with(&f.path, id, 0, &tone);
    }
    let mut s = asset(&f, &anti(48_000, |_| 0.05));
    s.range_mode = "scene".into();
    s.looping = true;
    s.duck_db = 12.;
    save(&f, ids[0], ids[0], &s);
    let t = std::time::Instant::now();
    open(&f, ch).next_block(2000).unwrap();
    let spent = t.elapsed();
    println!("冷启动首开 {} 秒长章 {spent:?}", ids.len() * 3);
    assert!(spent.as_secs_f64() < 5., "{spent:?}");
}

/// I1：估计增益开播后平滑收敛，不出现台阶；放完后再打开即用整章精确值。
#[test]
fn long_chapter_gain_converges_smoothly_to_exact_measurement() {
    let f = long_book(110);
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    // 前一分多钟很轻（句增益到顶仍偏轻），后面正常，开头的估计必然偏离整章。
    for (i, &id) in ids.iter().enumerate() {
        let level = if i < 30 { 0.012 } else { 0.3 };
        make_ready_with(&f.path, id, 0, &voice_tone(level));
    }
    let mut s = asset(&f, &anti(48_000, |_| 0.01));
    s.range_mode = "chapter".into();
    s.looping = true;
    save(&f, ids[0], ids[0], &s);
    let bed = side(&pull(&open(&f, ch)).0);
    let start = f.project.mix_positions(ch).unwrap()[0].start_frame as usize + 4800;
    let step = bed[start..bed.len() - 4800]
        .windows(2)
        .map(|w| (w[1] / w[0]).log10().abs() * 20.)
        .fold(0., f32::max);
    assert!(step < 1e-3, "相邻样本增益跳 {step} dB");
    let exact = side(&pull(&open(&f, ch)).0);
    let n = bed.len();
    assert!(
        (exact[start] - exact[n - 4800]).abs() < 1e-7,
        "第二次打开增益固定"
    );
    assert!(
        (bed[n - 4800] - exact[n - 4800]).abs() < 1e-6,
        "已收敛到精确值"
    );
    assert!(bed[start] > exact[start] * 1.1, "这个用例应当真的发生收敛");
}

/// 场景对白取样与正文播放逐样本一致，句间停顿一致。
#[test]
fn dialogue_clips_reuse_chapter_assembly() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let clips = f.project.dialogue_clips(ch, ids[1..4].to_vec()).unwrap();
    let mut s = asset(&f, &anti(480, |_| 1e-7));
    s.duck_db = 0.;
    save(&f, ids[0], ids[0], &s);
    let (pcm, _) = pull(&open(&f, ch));
    let voice = mid(&pcm);
    let line = f.project.chapter_timeline(ch).unwrap();
    assert_eq!(clips[0].lead_frames, 0);
    for (i, clip) in clips.iter().enumerate() {
        let e = &line.entries[i + 1];
        assert_eq!(clip.segment_id, e.segment_id);
        let x = f32le(&clip.pcm_f32le);
        let at = e.start_ms as usize * 48;
        let error = x
            .iter()
            .zip(&voice[at..])
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max);
        assert!(error < 1e-4, "第 {i} 句偏差 {error}");
        if i > 0 {
            let gap = e.start_ms - line.entries[i].end_ms;
            assert_eq!(clip.lead_frames / 48, gap);
        }
    }
    make_ready(&f.path, ids[5], 3);
    assert!(f.project.dialogue_clips(ch, vec![i64::MAX]).is_err());
}
