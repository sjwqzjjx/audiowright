// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放拉流：整章、等渲染、补上后继续、从中间开始。

mod common;

use aw_ffi::{AudioBlock, BlockState, ChapterStream};
use common::{SR, create, f32le, make_ready, narrated, ready_chapter, segment_ids};

/// 拉到 End 或 Waiting 为止，返回样本和最后一块。
fn pull(stream: &ChapterStream, max_ms: u32) -> (Vec<f32>, AudioBlock) {
    let mut out = Vec::new();
    let mut expected_start = None;
    loop {
        let b = stream.next_block(max_ms).expect("拉流");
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
