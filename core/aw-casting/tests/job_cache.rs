// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 通过真实项目和任务线程验证缓存、断点和计量，所有模型调用仅走内存替身。
mod common;

use aw_casting::{CastingConfig, CastingEvent, CastingRunner, CastingScope};
use aw_cloud::LlmError;
use aw_project::Project;
use common::{FakeLlm, auto_responder, events, lines_json, make_book, roster_json, wait_terminal};
use std::sync::Arc;

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 4,
    context_lines: 2,
};
fn auto() -> Arc<FakeLlm> {
    Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])))
}
fn run(p: &Project, llm: Arc<FakeLlm>, expected_pause: bool) -> CastingRunner {
    let (listener, rx) = events();
    let r =
        CastingRunner::start(p.path(), CastingScope::Book, llm, "模型甲", listener, SMALL).unwrap();
    terminal(&rx, expected_pause);
    r
}
fn terminal(rx: &std::sync::mpsc::Receiver<CastingEvent>, paused: bool) {
    let evs = wait_terminal(rx);
    assert!(
        if paused {
            matches!(evs.last(), Some(CastingEvent::Paused { .. }))
        } else {
            matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. }))
        },
        "{evs:?}"
    );
}

#[test]
fn validated_first_step_survives_pause_and_reopen_without_invalid_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let p = Project::open(&path).unwrap();
    let first = Arc::new(FakeLlm::scripted(vec![
        Ok(roster_json(&["林舟", "苏晴"])),
        Ok(lines_json(&["苏晴"; 4]).replace("\"emotion\"", "\"extra\":true,\"emotion\"")),
        Ok(lines_json(&["越权"; 4])),
        Ok("{}".into()),
    ]));
    let r = run(&p, first, true);
    let b = &r.batch_metrics()[0];
    assert_eq!((b.roster_requests, b.line_requests, b.retries), (1, 3, 2));
    assert!(!b.completed);
    assert_eq!(b.service.total_tokens, None);
    assert!(p.casting_drafts().unwrap().is_empty());
    assert!(p.casting_draft_characters().unwrap().is_empty());
    assert_eq!(p.casting_plan_len().unwrap(), 0);
    drop((r, p));
    let llm = auto();
    let (listener, rx) = events();
    let runner = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(llm.requests().len(), 1);
    assert_eq!(llm.requests()[0].schema_name, "casting_lines");
    assert_eq!(runner.batch_metrics()[0].roster_hits, 1);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.casting_drafts().unwrap().len(), 4);
    assert_eq!(p.casting_plan_len().unwrap(), 1);
}

#[test]
fn reopen_pronunciation_undo_and_single_chapter_hit_both_layers_but_text_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8);
    let p = Project::open(&path).unwrap();
    run(&p, auto(), false);
    let before = p.casting_drafts().unwrap();
    p.discard_casting().unwrap();
    let id = before.last().unwrap().segment_id;
    p.set_spoken_text(id, "改读音").unwrap();
    drop(p);
    let p = Project::open(&path).unwrap();
    let hot = auto();
    let r = run(&p, hot.clone(), false);
    assert!(hot.requests().is_empty());
    assert!(
        r.batch_metrics()
            .iter()
            .all(|m| m.roster_hits == 1 && m.line_hits == 1)
    );
    assert_eq!(before, p.casting_drafts().unwrap());
    p.update_segment_text(id, "“仅末句变了。”").unwrap();
    let changed = auto();
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, changed.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(changed.requests().len(), 2);
    assert!(
        changed
            .requests()
            .iter()
            .all(|r| r.user.contains("仅末句变了"))
    );
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    let undo = auto();
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, undo.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert!(undo.requests().is_empty());
    assert_eq!(p.casting_drafts().unwrap(), before);
    p.discard_casting().unwrap();
    let scoped = auto();
    let (listener, rx) = events();
    let only = CastingScope::Chapters(vec![p.chapters().unwrap()[0].id]);
    let _r = CastingRunner::start(&path, only, scoped.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    // 单独选这一章与全书选角的请求完全一致，直接用已有答案
    assert!(scoped.requests().is_empty());
    assert_eq!(p.casting_drafts().unwrap(), before);
}

#[test]
fn replan_model_and_batch_size_rewinds_before_first_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8);
    let p = Project::open(&path).unwrap();
    run(
        &p,
        Arc::new(FakeLlm::scripted(vec![
            Ok(roster_json(&["林舟", "苏晴"])),
            Ok(lines_json(&["林舟"; 4])),
            Err(LlmError::Network("断线".into())),
        ])),
        true,
    );
    let config = CastingConfig {
        batch_dialogue: 2,
        context_lines: 0,
    };
    let (listener, rx) = events();
    let failed = Arc::new(FakeLlm::scripted(vec![Err(LlmError::Auth("鉴权".into()))]));
    let _r = CastingRunner::resume_with_engine(
        &path,
        failed.clone(),
        "模型乙",
        listener,
        config,
        Some(&CastingScope::Book),
    )
    .unwrap();
    terminal(&rx, true);
    assert!(failed.requests()[0].user.contains("第0章第0句话"));
    assert!(p.casting_drafts().unwrap().is_empty());
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!((job.cursor_chapter, job.cursor_batch), (None, 0));
    assert!(aw_casting::mixed_engines(&job));
    let llm = auto();
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(llm.requests().len(), 8);
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 4);
    assert_eq!(p.casting_drafts().unwrap().len(), 8);
}

#[test]
fn local_rerun_and_manual_boundary_preserve_other_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 3, 4);
    let p = Project::open(&path).unwrap();
    run(&p, auto(), false);
    let ch = p.chapters().unwrap()[1].id;
    let before = p.casting_drafts().unwrap();
    let (listener, rx) = events();
    let llm = auto();
    let _r = CastingRunner::rerun_chapter(
        &path,
        llm.clone(),
        "模型甲",
        listener,
        &CastingScope::Book,
        ch,
    )
    .unwrap();
    terminal(&rx, false);
    assert_eq!(llm.requests().len(), 2);
    assert!(llm.requests().iter().all(|r| r.user.contains("第1章第")));
    assert_eq!(before, p.casting_drafts().unwrap());
    p.save_scene(before[6].segment_id, "屋里", "", "", true)
        .unwrap();
    let llm = auto();
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(llm.requests().len(), 4);
    assert!(llm.requests().iter().all(|r| r.user.contains("第1章第")
        && !(r.user.contains("第1章第1句话") && r.user.contains("第1章第2句话"))));
}

#[test]
fn lock_during_step_one_blocks_stale_second_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == aw_project::SegmentKind::Dialogue)
        .unwrap()
        .id;
    let speaker = p.characters().unwrap()[0].id;
    let once = std::sync::atomic::AtomicBool::new(true);
    let response = auto_responder(&["林舟", "苏晴"]);
    let llm = Arc::new(
        FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
            if once.swap(false, std::sync::atomic::Ordering::SeqCst) {
                Project::open(&path)
                    .unwrap()
                    .set_segment_speaker(id, speaker)
                    .unwrap();
            }
            response(req)
        })),
    );
    run(&p, llm.clone(), false);
    let requests = llm.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].schema_name, "casting_roster");
    // 模型收到的是完整标记，正文在标记之外单独转义。
    let name = &p.characters().unwrap()[0].name;
    let marker = format!("[人工确认 {name}] “第0章第0句话。”");
    assert!(requests[2].user.contains(&marker), "{}", requests[2].user);
    assert!(!requests[2].user.contains("\\u005b人工确认"));
    assert_eq!(p.casting_drafts().unwrap().len(), 3);
}

#[test]
fn meter_separates_steps_retries_and_missing_usage() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&make_book(dir.path(), 1, 4)).unwrap();
    let once = std::sync::atomic::AtomicBool::new(true);
    let auto = auto_responder(&["林舟", "苏晴"]);
    let llm = Arc::new(
        FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
            std::thread::sleep(std::time::Duration::from_millis(8));
            if once.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Ok("{}".into());
            }
            auto(req)
        })),
    );
    let runner = run(&p, llm.clone(), false);
    let stats = &runner.batch_metrics()[0];
    assert_eq!(
        (stats.roster_requests, stats.line_requests, stats.retries),
        (2, 1, 1)
    );
    assert!(stats.roster_ms >= 16 && stats.line_ms >= 8 && stats.retry_ms >= 8);
    let n: usize = llm
        .requests()
        .iter()
        .map(|r| r.user.chars().count() + r.system.chars().count() + r.schema_json.chars().count())
        .sum();
    assert_eq!(stats.input_chars, n as u64);
    assert_eq!(
        (stats.service.http_requests, stats.service.total_tokens),
        (0, None)
    );
}

#[test]
fn damaged_draft_is_repaired_before_advancing_past_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8);
    let p = Project::open(&path).unwrap();
    run(
        &p,
        Arc::new(FakeLlm::scripted(vec![
            Ok(roster_json(&["林舟", "苏晴"])),
            Ok(lines_json(&["林舟"; 4])),
            Err(LlmError::Network("中断".into())),
        ])),
        true,
    );
    let mut row = p.casting_drafts().unwrap()[0].clone();
    let chapter = p.chapters().unwrap()[0].id;
    row.speaker_name = Some("损坏的草稿".into());
    let at = aw_project::BatchTarget {
        chapter_id: chapter,
        epoch: p.chapter_casting_epoch(chapter).unwrap(),
        next_batch: Some(99),
    };
    p.update_casting_job(aw_project::CastingState::Running, None, None)
        .unwrap();
    p.save_casting_batch(&[row], &[], at).unwrap();
    let llm = auto();
    let (listener, rx) = events();
    let runner = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(runner.batch_metrics()[0].line_hits, 1);
    assert_eq!(llm.requests().len(), 2);
    let lines = p.casting_drafts().unwrap();
    assert_eq!(lines.len(), 8);
    assert!(
        lines
            .iter()
            .all(|d| d.speaker_name.as_deref() == Some("林舟"))
    );
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 2);
}

#[test]
fn opt_in_local_review_is_metered_and_invalid_evidence_goes_to_manual_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let llm = Arc::new(FakeLlm::scripted(vec![
        Ok(roster_json(&["林舟", "苏晴"])),
        Ok(lines_json(&["林舟"; 4])),
        Ok(r#"{"changes":[{"line":4,"speaker":"苏晴","evidence":[999]}]}"#.into()),
    ]));
    let (listener, rx) = events();
    let r = CastingRunner::start_with_review(
        &path,
        CastingScope::Book,
        llm.clone(),
        "模型甲",
        listener,
        SMALL,
        true,
    )
    .unwrap();
    terminal(&rx, false);
    assert_eq!(r.batch_metrics()[0].review_requests, 1);
    assert_eq!(llm.requests()[2].schema_name, "casting_review");
    let p = Project::open(&path).unwrap();
    let rows = p.casting_drafts().unwrap();
    assert!(
        rows.iter()
            .all(|d| d.speaker_name.as_deref() == Some("林舟"))
    );
    assert!(rows.iter().any(|d| d.confidence < 0.8));
}

#[test]
fn force_rerun_preserves_verified_prefix_and_never_reuses_an_older_force_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 4);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[1].id;
    for _ in 0..2 {
        run(&p, auto(), false);
        let (listener, rx) = events();
        let llm = auto();
        let runner = CastingRunner::rerun_chapter(
            &path,
            llm.clone(),
            "模型甲",
            listener,
            &CastingScope::Book,
            ch,
        )
        .unwrap();
        terminal(&rx, false);
        assert_eq!(llm.requests().len(), 2);
        assert!(llm.requests().iter().all(|r| r.user.contains("第1章第")));
        assert!(runner.batch_metrics()[0].restored);
        p.discard_casting().unwrap();
    }
}

#[test]
fn split_roster_survives_failed_attribution_without_repeating_truncations() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let p = Project::open(&path).unwrap();
    let truncated = || Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into()));
    let first = Arc::new(FakeLlm::scripted(vec![
        truncated(),
        truncated(),
        truncated(),
        Ok(roster_json(&["林舟"])),
        Ok(roster_json(&["苏晴"])),
        Err(LlmError::Network("断线".into())),
    ]));
    let runner = run(&p, first, true);
    assert_eq!(runner.batch_metrics()[0].splits, 1);
    assert!(p.casting_drafts().unwrap().is_empty());
    let llm = auto();
    let (listener, rx) = events();
    let runner = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    terminal(&rx, false);
    assert_eq!(llm.requests().len(), 1);
    assert_eq!(llm.requests()[0].schema_name, "casting_lines");
    assert_eq!(runner.batch_metrics()[0].roster_hits, 2);
    assert_eq!(p.casting_drafts().unwrap().len(), 4);
}
