// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染状态机、任务表和进度查询。

mod common;

use std::path::PathBuf;

use aw_project::{ChapterInfo, JobState, Project, ReadyInfo, SegmentStatus, cache_file};

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    p: Project,
    /// 0 内容简介（不朗读）、1 第一章、2 第二章、3 第三章
    chapters: Vec<ChapterInfo>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let chapters = p.chapters().unwrap();
    assert_eq!(chapters.len(), 4);
    assert!(!chapters[0].narrate);
    Fixture {
        _dir: dir,
        path,
        p,
        chapters,
    }
}

fn ids(p: &Project, chapter: i64) -> Vec<i64> {
    p.segments(chapter, 0, 1000)
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect()
}

fn ready(key: &str) -> ReadyInfo {
    ReadyInfo {
        render_key: Some(key.into()),
        model_id: Some("m-small".into()),
        model_profile: Some("p-small".into()),
        duration_ms: 1200,
    }
}

#[test]
fn lookahead_crosses_chapters_and_skips_non_narrated() {
    let f = fixture();
    let ch1 = ids(&f.p, f.chapters[1].id);
    let ch2 = ids(&f.p, f.chapters[2].id);
    let ch3 = ids(&f.p, f.chapters[3].id);
    let last = *ch1.last().unwrap();
    let got: Vec<i64> =
        f.p.lookahead_from(last, 3)
            .unwrap()
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
    assert_eq!(got, vec![last, ch2[0], ch2[1]]);

    f.p.set_chapter_narrate(f.chapters[2].id, false).unwrap();
    let got: Vec<i64> =
        f.p.lookahead_from(last, 2)
            .unwrap()
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
    assert_eq!(got, vec![last, ch3[0]]);
}

#[test]
fn deleted_segment_lookups_return_none() {
    let f = fixture();
    let chapter = f.chapters[1].id;
    let id = ids(&f.p, chapter)[1];
    let idx = f.p.candidate(id).unwrap().idx;
    f.p.update_segment_text(id, "删掉重建。").unwrap();
    assert_eq!(f.p.lookahead_from(id, 3).unwrap(), None);
    assert_eq!(f.p.find_candidate(id).unwrap(), None);
    let new = f.p.segment_id_at(chapter, idx).unwrap().unwrap();
    assert_ne!(new, id);
    assert_eq!(f.p.segment_id_at(chapter, 9999).unwrap(), None);
}

#[test]
fn candidate_carries_render_inputs() {
    let f = fixture();
    let id = ids(&f.p, f.chapters[1].id)[1];
    let c = f.p.candidate(id).unwrap();
    assert_eq!(c.chapter_id, f.chapters[1].id);
    assert_eq!(c.nonce, 0);
    assert_eq!(c.status, SegmentStatus::Pending);
    assert!(!c.text_spoken.is_empty());
    assert_eq!(c.character_voice, None);
}

#[test]
fn unready_in_chapter_excludes_ready_and_failed() {
    let f = fixture();
    let ch = f.chapters[1].id;
    let all = ids(&f.p, ch);
    f.p.mark_ready(all[0], 0, &ready("k0")).unwrap();
    f.p.mark_failed(all[1], 0, "坏了").unwrap();
    f.p.mark_rendering(all[2], 0).unwrap();
    let got: Vec<i64> =
        f.p.unready_in_chapter(ch, 100)
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
    assert_eq!(got, all[3..].to_vec());
    // 不朗读的章没有候选
    assert!(
        f.p.unready_in_chapter(f.chapters[0].id, 100)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn enqueue_is_idempotent_and_resets_failed() {
    let f = fixture();
    let ch = f.chapters[1].id;
    let first = ids(&f.p, ch)[0];
    f.p.mark_failed(first, 0, "坏了").unwrap();
    assert_eq!(f.p.enqueue_chapters(&[ch], 0).unwrap(), 1);
    assert_eq!(f.p.segment(first).unwrap().status, SegmentStatus::Pending);
    assert_eq!(f.p.enqueue_chapters(&[ch], 0).unwrap(), 0);
    assert_eq!(f.p.queued_job_chapters().unwrap(), vec![ch]);
    // 完成后再排队会重新入队
    f.p.set_job_state(ch, JobState::Done).unwrap();
    assert_eq!(f.p.enqueue_chapters(&[ch], 0).unwrap(), 1);
    assert_eq!(f.p.queue().unwrap().len(), 1);
}

#[test]
fn queued_order_priority_then_time_then_idx() {
    let f = fixture();
    let (c1, c2, c3) = (f.chapters[1].id, f.chapters[2].id, f.chapters[3].id);
    f.p.enqueue_chapters(&[c3, c2], 0).unwrap();
    f.p.enqueue_chapters(&[c1], 5).unwrap();
    // 同一次排队的 enqueued_at 相同，按章序
    assert_eq!(f.p.queued_job_chapters().unwrap(), vec![c1, c2, c3]);
    f.p.set_job_state(c1, JobState::Cancelled).unwrap();
    assert_eq!(f.p.queued_job_chapters().unwrap(), vec![c2, c3]);
    assert_eq!(f.p.cancel_all_jobs().unwrap(), 2);
    assert!(f.p.queued_job_chapters().unwrap().is_empty());
    let q = f.p.queue().unwrap();
    assert_eq!(q.len(), 3);
    assert!(q.iter().all(|j| j.state == JobState::Cancelled));
}

#[test]
fn chapter_ids_for_volume_and_book_are_narrated_only() {
    let f = fixture();
    let vol = f.p.volumes().unwrap()[0].id;
    assert_eq!(
        f.p.volume_chapter_ids(vol).unwrap(),
        vec![f.chapters[1].id, f.chapters[2].id]
    );
    assert_eq!(
        f.p.book_chapter_ids().unwrap(),
        vec![f.chapters[1].id, f.chapters[2].id, f.chapters[3].id]
    );
}

#[test]
fn mark_ready_sets_columns_and_status_counts() {
    let f = fixture();
    let ch = f.chapters[1].id;
    let all = ids(&f.p, ch);
    f.p.mark_ready(all[0], 0, &ready("abc")).unwrap();
    f.p.mark_failed(all[1], 0, "坏了").unwrap();
    f.p.mark_rendering(all[2], 0).unwrap();
    let s = f.p.chapter_render_status(ch).unwrap();
    assert_eq!(s.total as usize, all.len());
    assert_eq!((s.ready, s.failed, s.rendering), (1, 1, 1));
    let est = f.chapters[1].est_duration_ms;
    let remaining = est * (all.len() as u64 - 1) / all.len() as u64;
    assert_eq!(s.est_remaining_ms, remaining);
    assert_eq!(
        f.p.model_for_key("abc").unwrap().as_deref(),
        Some("m-small")
    );
    assert_eq!(f.p.model_for_key("nope").unwrap(), None);
    assert!(f.p.referenced_render_keys().unwrap().contains("abc"));
    // mark_ready 清掉之前的错误
    f.p.mark_ready(all[1], 0, &ready("def")).unwrap();
    assert_eq!(f.p.segment(all[1]).unwrap().status, SegmentStatus::Ready);
    f.p.mark_pending(all[2], 0).unwrap();
    assert_eq!(f.p.segment(all[2]).unwrap().status, SegmentStatus::Pending);
}

#[test]
fn volume_and_book_status_ignore_non_narrated() {
    let f = fixture();
    let vol = f.p.volumes().unwrap()[0].id;
    let n1 = ids(&f.p, f.chapters[1].id).len() as u32;
    let n2 = ids(&f.p, f.chapters[2].id).len() as u32;
    let n3 = ids(&f.p, f.chapters[3].id).len() as u32;
    assert_eq!(f.p.volume_render_status(vol).unwrap().total, n1 + n2);
    assert_eq!(f.p.book_render_status().unwrap().total, n1 + n2 + n3);
    f.p.set_chapter_narrate(f.chapters[2].id, false).unwrap();
    assert_eq!(f.p.volume_render_status(vol).unwrap().total, n1);
}

#[test]
fn mark_stale_unless_profile_compares_profile_not_model() {
    let f = fixture();
    let all = ids(&f.p, f.chapters[1].id);
    f.p.mark_ready(all[0], 0, &ready("a")).unwrap();
    // 档位 p-small，但服务回退到别的模型：按档位比，不置过时
    let fallback = ReadyInfo {
        model_id: Some("m-other".into()),
        ..ready("b")
    };
    f.p.mark_ready(all[1], 0, &fallback).unwrap();
    // v4 之前合成、没有档位的句子
    let legacy = ReadyInfo {
        model_profile: None,
        ..ready("c")
    };
    f.p.mark_ready(all[2], 0, &legacy).unwrap();
    // 停顿句 / 空白句没有键
    let blank = ReadyInfo {
        render_key: None,
        model_profile: None,
        ..ready("x")
    };
    f.p.mark_ready(all[3], 0, &blank).unwrap();
    assert_eq!(f.p.mark_stale_unless_profile("p-small").unwrap(), 1);
    assert_eq!(f.p.segment(all[0]).unwrap().status, SegmentStatus::Ready);
    assert_eq!(f.p.segment(all[1]).unwrap().status, SegmentStatus::Ready);
    assert_eq!(f.p.segment(all[2]).unwrap().status, SegmentStatus::Stale);
    assert_eq!(f.p.segment(all[3]).unwrap().status, SegmentStatus::Ready);
    // 置过时同时 rev + 1：在飞的旧档位结果回来会被丢弃
    assert!(!f.p.mark_ready(all[2], 0, &legacy).unwrap());
    assert_eq!(f.p.mark_stale_unless_profile("p-large").unwrap(), 2);
}

#[test]
fn segment_audio_path_requires_ready_and_file() {
    let f = fixture();
    let id = ids(&f.p, f.chapters[1].id)[1];
    let key = "ab".repeat(32);
    assert_eq!(f.p.segment_audio_path(id).unwrap(), None);
    f.p.mark_ready(id, 0, &ready(&key)).unwrap();
    // 文件还不存在
    assert_eq!(f.p.segment_audio_path(id).unwrap(), None);
    let file = cache_file(&f.path, &key);
    assert!(file.ends_with(format!("cache/audio/ab/{key}.wav")));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(f.p.segment_audio_path(id).unwrap(), Some(file));
}

#[test]
fn bump_nonce_increments_and_stales() {
    let f = fixture();
    let id = ids(&f.p, f.chapters[1].id)[1];
    f.p.mark_ready(id, 0, &ready("k")).unwrap();
    f.p.bump_nonce(id).unwrap();
    f.p.bump_nonce(id).unwrap();
    let c = f.p.candidate(id).unwrap();
    assert_eq!(c.nonce, 2);
    assert_eq!(c.status, SegmentStatus::Stale);
}

#[test]
fn progress_counts_cover_queued_chapters() {
    let f = fixture();
    let (c1, c2) = (f.chapters[1].id, f.chapters[2].id);
    let a = ids(&f.p, c1);
    let b = ids(&f.p, c2);
    assert_eq!(f.p.progress_counts().unwrap(), (0, 0, 0));
    f.p.enqueue_chapters(&[c1], 0).unwrap();
    f.p.mark_ready(a[0], 0, &ready("k")).unwrap();
    f.p.mark_failed(a[1], 0, "x").unwrap();
    // 不在队列里的章不算
    f.p.mark_ready(b[0], 0, &ready("k2")).unwrap();
    let n = a.len() as u32;
    assert_eq!(f.p.progress_counts().unwrap(), (n - 2, 1, 1));
    // 完成的章仍计入就绪和失败，不再计入待合成
    f.p.set_job_state(c1, aw_project::JobState::Done).unwrap();
    assert_eq!(f.p.progress_counts().unwrap(), (0, 1, 1));
}

#[test]
fn assembly_segments_reports_paths_and_blank() {
    let f = fixture();
    let chapter = f.chapters[1].id;
    let all = ids(&f.p, chapter);
    assert!(all.len() >= 3);
    let key = "cd".repeat(32);
    f.p.mark_ready(all[0], 0, &ready(&key)).unwrap();
    let file = cache_file(&f.path, &key);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"x").unwrap();
    // 就绪但缓存文件不存在
    f.p.mark_ready(all[1], 0, &ready(&"ef".repeat(32))).unwrap();

    let segs = f.p.assembly_segments(chapter).unwrap();
    assert_eq!(segs.iter().map(|s| s.id).collect::<Vec<_>>(), all);
    assert!(segs.windows(2).all(|w| w[0].idx < w[1].idx));
    assert_eq!(segs[0].audio_path.as_deref(), Some(file.as_path()));
    assert_eq!(segs[0].status, SegmentStatus::Ready);
    assert_eq!(segs[1].audio_path, None);
    assert_eq!(segs[1].status, SegmentStatus::Ready);
    assert_eq!(segs[2].audio_path, None);
    assert_eq!(segs[2].status, SegmentStatus::Pending);
    let pause = aw_project::SegmentKind::Pause;
    assert!(segs.iter().filter(|s| s.kind != pause).all(|s| !s.blank));
    assert!(segs.iter().filter(|s| s.kind == pause).all(|s| s.blank));
    let info = f.p.segment(all[0]).unwrap();
    assert_eq!(segs[0].kind, info.kind);
    assert_eq!(segs[0].para_idx, info.para_idx);
    assert_eq!(segs[0].pause_ms, info.pause_ms);
}

#[test]
fn assembly_segments_until_reads_incrementally_with_digest() {
    let f = fixture();
    let chapter = f.chapters[1].id;
    let full = f.p.assembly_segments(chapter).unwrap();
    assert!(full.len() >= 3);
    // 从第 1 句读到第一句非 Pending 以外……这里让 stop 在第 2 句停
    let stop_id = full[2].id;
    let (digest, got) =
        f.p.assembly_segments_until(chapter, full[1].idx, &mut |s| s.id == stop_id)
            .unwrap();
    assert_eq!(got, full[1..=2].to_vec());
    assert_eq!(digest, aw_project::AssemblyDigest::default().with(&full[0]));
    // 读到章末
    let (d0, all) =
        f.p.assembly_segments_until(chapter, 0, &mut |_| false)
            .unwrap();
    assert_eq!(d0, aw_project::AssemblyDigest::default());
    assert_eq!(all, full);
    // 前面的句子换一版：摘要变了
    f.p.bump_nonce(full[0].id).unwrap();
    let (changed, _) =
        f.p.assembly_segments_until(chapter, full[1].idx, &mut |_| true)
            .unwrap();
    assert_ne!(changed, digest);
}
