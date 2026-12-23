// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流：整章、等渲染、补上后继续、从中间开始。

mod common;

use aw_ffi::{AudioBlock, BlockState, ChapterStream, StreamOptions};
use common::{SR, create, f32le, make_ready, narrated, ready_chapter, segment_ids};

/// 拉到 End 或 Waiting 为止，返回样本和最后一块。
fn pull(stream: &ChapterStream, max_ms: u32) -> (Vec<f32>, AudioBlock) {
    let mut out = Vec::new();
    let mut expected_start = None;
    loop {
        let b = stream.next_block(max_ms).expect("拉流");
        assert_eq!(b.channels, 1);
        if let Some(s) = expected_start {
            assert_eq!(b.start_ms, s, "时间戳不连续");
        }
        expected_start = Some(b.end_ms);
        if b.state != BlockState::Audio {
            assert!(b.pcm_f32le.is_empty());
            return (out, b);
        }
        assert_eq!(b.sample_rate, SR);
        assert!(!b.pcm_f32le.is_empty());
        assert!(b.pcm_f32le.len() / 4 <= (SR * max_ms / 1000) as usize);
        out.extend(f32le(&b.pcm_f32le));
    }
}

#[test]
fn stream_all_ready_until_end() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let t = f.project.chapter_timeline(ch).unwrap();
    let s = ChapterStream::open(f.project.clone(), ch, 0).expect("打开");
    let (pcm, last) = pull(&s, 1000);
    assert_eq!(last.state, BlockState::End);
    assert_eq!(pcm.len() as u64 * 1000 / u64::from(SR), t.duration_ms);
    assert!(pcm.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    // End 之后继续拉还是 End
    assert_eq!(s.next_block(1000).unwrap().state, BlockState::End);
}

#[test]
fn waiting_for_render_on_missing_segment() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let t = f.project.chapter_timeline(ch).unwrap();
    let s = ChapterStream::open(f.project.clone(), ch, 0).expect("打开");
    let (pcm, last) = pull(&s, 20_000);
    assert_eq!(
        last.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    assert_eq!(pcm.len() as u64 * 1000 / u64::from(SR), t.duration_ms);
    // 还没补上：再拉仍是等待，位置不动
    let again = s.next_block(20_000).unwrap();
    assert_eq!(
        again.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    assert_eq!(again.start_ms, last.start_ms);
}

#[test]
fn stream_resumes_after_segment_becomes_ready() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let s = ChapterStream::open(f.project.clone(), ch, 0).expect("打开");
    let (first, _) = pull(&s, 500);
    make_ready(&f.path, ids[2], 0);
    let (rest, last) = pull(&s, 500);
    assert_eq!(last.state, BlockState::End);
    let full = f.project.chapter_timeline(ch).unwrap();
    assert!(full.complete);
    let total = (first.len() + rest.len()) as u64;
    assert_eq!(total * 1000 / u64::from(SR), full.duration_ms);
    // 接缝处在停顿里：没有跳变
    assert!(rest[..100].iter().all(|v| v.abs() < 1e-3));
}

#[test]
fn start_ms_skips() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let whole = ChapterStream::open(f.project.clone(), ch, 0).unwrap();
    let (all, _) = pull(&whole, 20_000);
    let s = ChapterStream::open(f.project.clone(), ch, 2000).unwrap();
    let b = s.next_block(1000).unwrap();
    assert_eq!(b.start_ms, 2000);
    let (tail, _) = pull(&s, 1000);
    let got: Vec<f32> = f32le(&b.pcm_f32le).into_iter().chain(tail).collect();
    let k = (2 * SR) as usize;
    assert_eq!(got.len(), all.len() - k);
    // 2000 ms 在第一句里：限幅器重新起步，核对长度、有限，并且 10 ms 淡入、起点为 0
    assert!(got.iter().all(|v| v.is_finite()));
    let fade = (SR / 100) as usize;
    assert_eq!(got[0], 0.0);
    assert!(
        got[..fade]
            .iter()
            .enumerate()
            .all(|(i, v)| v.abs() <= i as f32 / fade as f32 + 1e-6)
    );
}

#[test]
fn open_unknown_chapter_is_invalid() {
    let f = create();
    assert!(matches!(
        ChapterStream::open(f.project.clone(), 9_999_999, 0),
        Err(aw_ffi::AudioError::Invalid { .. })
    ));
}

/// 第一个明显不为 0 的样本下标。
fn onset(pcm: &[f32]) -> usize {
    pcm.iter().position(|v| v.abs() > 1e-3).expect("有声音")
}

#[test]
fn replaying_played_segment_does_not_block_and_remaps() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let s = ChapterStream::open(f.project.clone(), ch, 0).expect("打开");
    let (_, last) = pull(&s, 500);
    assert_eq!(
        last.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    // 已经播过的第 0 句被“换一版”，又一次失败：都不应让播放去等它
    let p = aw_project::Project::open(&f.path).unwrap();
    p.bump_nonce(ids[0]).unwrap();
    let again = s.next_block(500).unwrap();
    assert_eq!(
        again.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    assert_eq!(again.start_ms, last.start_ms);
    let rev = p.candidate(ids[0]).unwrap().rev;
    assert!(p.mark_failed(ids[0], rev, "坏了").unwrap());
    let again = s.next_block(500).unwrap();
    assert_eq!(
        again.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    // 第 0 句以不同长度就绪，第 2 句也就绪：从新计划里第 2 句的起点（第 1 句之后）接着播
    p.bump_nonce(ids[0]).unwrap();
    make_ready(&f.path, ids[0], 1);
    make_ready(&f.path, ids[2], 0);
    let full = f.project.chapter_timeline(ch).unwrap();
    assert!(full.complete);
    let e1 = full.entries[1];
    let e2 = full.entries[2];
    assert_eq!(e1.segment_id, ids[1]);
    let (rest, end) = pull(&s, 500);
    assert_eq!(end.state, BlockState::End);
    let first = rest.len() as u64 * 1000 / u64::from(SR);
    assert!(
        (first as i64 - (full.duration_ms - e1.end_ms) as i64).abs() <= 1,
        "续播长度 {first} ms，应为 {} ms",
        full.duration_ms - e1.end_ms
    );
    let lead = (e2.start_ms - e1.end_ms) as usize * SR as usize / 1000;
    let at = onset(&rest);
    assert!(
        at.abs_diff(lead) <= (SR / 500) as usize,
        "第 2 句在 {at}，应在 {lead}"
    );
}

#[test]
fn remapped_start_reports_new_timeline_position() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let s = ChapterStream::open(f.project.clone(), ch, 0).expect("打开");
    pull(&s, 500);
    let p = aw_project::Project::open(&f.path).unwrap();
    p.bump_nonce(ids[1]).unwrap();
    make_ready(&f.path, ids[1], 3);
    make_ready(&f.path, ids[2], 0);
    let full = f.project.chapter_timeline(ch).unwrap();
    let b = s.next_block(500).unwrap();
    assert_eq!(b.state, BlockState::Audio);
    assert_eq!(b.start_ms, full.entries[1].end_ms, "起点按新时间线换算");
}

fn mark_failed(f: &common::Fixture, segment_id: i64) {
    let p = aw_project::Project::open(&f.path).unwrap();
    let c = p.candidate(segment_id).unwrap();
    assert!(p.mark_failed(segment_id, c.rev, "测试失败").unwrap());
}

/// seg4b I4：播放可以跳过合成失败的句子（插入正常停顿），时间线报出跳过的位置；默认仍然等它。
#[test]
fn failed_segment_is_skipped_when_requested() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    mark_failed(&f, ids[2]);
    let skip = StreamOptions { skip_failed: true };

    // 默认（导出口径）：失败句挡住
    let plain = ChapterStream::open(f.project.clone(), ch, 0).unwrap();
    let (_, last) = pull(&plain, 20_000);
    assert_eq!(
        last.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );

    let t = f.project.chapter_timeline_with(ch, skip).unwrap();
    assert!(t.complete, "跳过失败句后整章可播");
    assert!(t.entries.iter().all(|e| e.segment_id != ids[2]));
    assert_eq!(t.skipped.len(), 1);
    let s = &t.skipped[0];
    assert_eq!((s.segment_id, s.segment_index), (ids[2], 3));
    let next = t
        .entries
        .iter()
        .find(|e| e.segment_id == ids[3])
        .expect("下一句");
    assert_eq!(s.at_ms, next.start_ms, "跳过点在下一句开始处");

    let stream = ChapterStream::open_with(f.project.clone(), ch, 0, skip).unwrap();
    let (pcm, last) = pull(&stream, 1000);
    assert_eq!(last.state, BlockState::End);
    assert_eq!(pcm.len() as u64 * 1000 / u64::from(SR), t.duration_ms);
}

/// 跳过模式下，失败句重试成功后流和时间线把它接回来。
#[test]
fn skipped_segment_comes_back_after_retry() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    mark_failed(&f, ids[2]);
    let skip = StreamOptions { skip_failed: true };
    make_ready(&f.path, ids[2], 7);
    let t = f.project.chapter_timeline_with(ch, skip).unwrap();
    assert!(t.skipped.is_empty());
    assert!(t.entries.iter().any(|e| e.segment_id == ids[2]));
}

/// 跳过模式下正在等的句子合成失败了：不再卡住，接着播后面的。
#[test]
fn waiting_segment_that_fails_is_skipped() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let skip = StreamOptions { skip_failed: true };
    let s = ChapterStream::open_with(f.project.clone(), ch, 0, skip).unwrap();
    let (_, last) = pull(&s, 500);
    assert_eq!(
        last.state,
        BlockState::WaitingForRender { segment_id: ids[2] }
    );
    mark_failed(&f, ids[2]);
    let (rest, last) = pull(&s, 500);
    assert_eq!(last.state, BlockState::End);
    assert!(!rest.is_empty());
}

#[test]
fn mixed_rate_prefix_resume_remaps_the_played_frames() {
    let f = create();
    let ch = narrated(&f)[1].id;
    let ids = segment_ids(&f, ch);
    ready_chapter(&f, ch, &[1]);
    let stream = ChapterStream::open(f.project.clone(), ch, 0).unwrap();
    let (prefix, waiting) = pull(&stream, 500);
    assert_eq!(
        waiting.state,
        BlockState::WaitingForRender { segment_id: ids[1] }
    );
    make_ready(&f.path, ids[1], 0);
    let p = aw_project::Project::open(&f.path).unwrap();
    let key = p.candidate(ids[1]).unwrap().render_key.unwrap();
    let pcm: Vec<u8> = (0..44_100)
        .flat_map(|i| (0.2 * (i as f32 * 0.05).sin()).to_le_bytes())
        .collect();
    aw_render::AudioCache::new(&f.path)
        .write(&key, 44_100, &pcm)
        .unwrap();
    let resumed = stream.next_block(60_000).unwrap();
    assert_eq!(resumed.start_ms, waiting.end_ms);
    assert_eq!(resumed.sample_rate, 48_000);
    let all = ChapterStream::open(f.project.clone(), ch, 0)
        .unwrap()
        .next_block(60_000)
        .unwrap();
    assert_eq!(
        all.pcm_f32le.len() / 4,
        prefix.len() * 2 + resumed.pcm_f32le.len() / 4
    );
    assert_eq!(stream.next_block(1000).unwrap().state, BlockState::End);
}

#[test]
fn seek_beyond_end_clamps_to_the_last_frame_without_overflow() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let t = f.project.chapter_timeline(ch).unwrap();
    let stream = ChapterStream::open(f.project.clone(), ch, u64::MAX).unwrap();
    let end = stream.next_block(125).unwrap();
    assert_eq!(end.state, BlockState::End);
    assert_eq!(end.start_ms, t.duration_ms);
    assert_eq!(end.end_ms, t.duration_ms);
}
