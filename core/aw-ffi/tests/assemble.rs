// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章时间线：就绪判断、前缀、空白句、失败句、缓存失效。

mod common;

use aw_ffi::{SegmentKind, StreamOptions};
use common::{create, make_ready, narrated, ready_chapter, segment_ids};

#[test]
fn timeline_complete_when_all_ready() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let t = f.project.chapter_timeline(ch).expect("时间线");
    assert!(t.complete);
    assert_eq!(t.first_unready_id, None);
    let segs = f.project.segments(ch, 0, 1000).expect("句子");
    assert_eq!(t.entries.len(), segs.len());
    assert_eq!(
        t.entries.iter().map(|e| e.segment_id).collect::<Vec<_>>(),
        segs.iter().map(|s| s.id).collect::<Vec<_>>()
    );
    assert!(t.entries.windows(2).all(|w| w[0].end_ms <= w[1].start_ms));
    assert!(t.entries.iter().all(|e| e.start_ms < e.end_ms));
    // 章首 1500 ms、章尾 1500 ms
    assert_eq!(t.entries[0].start_ms, 1500);
    assert!(t.duration_ms >= t.entries.last().unwrap().end_ms + 1499);
    assert!(segs.iter().any(|s| s.kind == SegmentKind::Pause));
}

#[test]
fn timeline_prefix_when_partial() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[2]);
    let ids = segment_ids(&f, ch);
    let t = f.project.chapter_timeline(ch).expect("时间线");
    assert!(!t.complete);
    assert_eq!(t.first_unready_id, Some(ids[2]));
    assert_eq!(
        t.entries.iter().map(|e| e.segment_id).collect::<Vec<_>>(),
        ids[..2].to_vec()
    );
    // 不含前缀计划的章尾停顿
    assert_eq!(t.duration_ms, t.entries[1].end_ms);
}

/// 目标句已有音频也得等前缀。前面一句补齐后，下一处缺口才是播放要等的句子。
#[test]
fn playback_frontier_moves_and_clears_when_last_sentence_fails() {
    let f = create();
    // 第二章末句前没有显式停顿，前缀不应包含章尾停顿。
    let ch = narrated(&f)[1].id;
    let ids = segment_ids(&f, ch);
    let last = *ids.last().unwrap();
    ready_chapter(&f, ch, &[1, ids.len() - 1]);
    let timeline = || {
        f.project
            .chapter_timeline_with(ch, StreamOptions { skip_failed: true })
            .unwrap()
    };
    assert_eq!(timeline().first_unready_id, Some(ids[1]));
    make_ready(&f.path, ids[1], 0);
    let before = timeline();
    assert_eq!(before.first_unready_id, Some(last));
    assert!(!before.complete);

    // 前缀内容不变，但跳过末句后要改用整章计划，恢复章尾停顿。
    let p = aw_project::Project::open(&f.path).unwrap();
    let rev = p.candidate(last).unwrap().rev;
    assert!(p.mark_failed(last, rev, "测试失败").unwrap());
    let after = timeline();
    assert_eq!(after.first_unready_id, None);
    assert!(after.complete);
    assert_eq!(after.skipped[0].segment_id, last);
    assert!(after.duration_ms > before.duration_ms);
    assert_eq!(
        f.project.chapter_timeline(ch).unwrap().first_unready_id,
        Some(last)
    );
}

#[test]
fn failed_segment_counts_as_unready() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[1]);
    let id = segment_ids(&f, ch)[1];
    let p = aw_project::Project::open(&f.path).unwrap();
    let rev = p.candidate(id).unwrap().rev;
    assert!(p.mark_failed(id, rev, "坏了").unwrap());
    let t = f.project.chapter_timeline(ch).expect("时间线");
    assert!(!t.complete);
    assert_eq!(t.entries.len(), 1);
}

#[test]
fn blank_ready_segment_is_skipped() {
    let f = create();
    let ch = narrated(&f)[0].id;
    let ids = segment_ids(&f, ch);
    ready_chapter(&f, ch, &[1]);
    // 第 1 句改成空白朗读文本，渲染器会把它直接置就绪、不写缓存
    f.project.set_spoken_text(ids[1], "  ".into()).unwrap();
    let p = aw_project::Project::open(&f.path).unwrap();
    let rev = p.candidate(ids[1]).unwrap().rev;
    let info = aw_project::ReadyInfo {
        render_key: None,
        model_id: None,
        model_profile: None,
        duration_ms: 0,
    };
    assert!(p.mark_ready(ids[1], rev, &info).unwrap());
    let t = f.project.chapter_timeline(ch).expect("时间线");
    assert!(t.complete);
    assert!(t.entries.iter().all(|e| e.segment_id != ids[1]));
    assert_eq!(t.entries.len(), ids.len() - 1);
}

#[test]
fn timeline_cache_invalidated_on_change() {
    let f = create();
    let ch = narrated(&f)[0].id;
    ready_chapter(&f, ch, &[]);
    let ids = segment_ids(&f, ch);
    let before = f.project.chapter_timeline(ch).expect("时间线");
    // 换一版：缓存路径变了，音频长度也变了
    let p = aw_project::Project::open(&f.path).unwrap();
    p.bump_nonce(ids[0]).unwrap();
    make_ready(&f.path, ids[0], 1);
    let after = f.project.chapter_timeline(ch).expect("时间线");
    assert_ne!(before.entries[0].end_ms, after.entries[0].end_ms);
    assert_eq!(after, f.project.chapter_timeline(ch).expect("再取一次"));
}
