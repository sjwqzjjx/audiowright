// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 后台选角任务：跑到待审核、暂停续跑、取消、同书互斥、崩溃遗留、纯旁白。

mod common;

use std::sync::Arc;
use std::time::Duration;

use aw_casting::{
    CastingConfig, CastingError, CastingEvent, CastingRunner, CastingScope, job_status, saved_scope,
};
use aw_cloud::LlmError;
use aw_project::{CastingState, Project};
use common::{FakeLlm, HangingLlm, auto_responder, events, make_book, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 4,
    context_lines: 2,
};

#[test]
fn runs_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 6); // 每章 2 批，共 4 批
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let runner = CastingRunner::start(
        &path,
        CastingScope::Book,
        llm.clone(),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    let evs = wait_terminal(&rx);
    let progress: Vec<_> = evs
        .iter()
        .filter_map(|e| match e {
            CastingEvent::Progress {
                done_batches,
                total_batches,
                recent,
            } => Some((*done_batches, *total_batches, recent.len())),
            _ => None,
        })
        .collect();
    assert_eq!(
        progress.iter().map(|p| p.0).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert!(progress.iter().all(|p| p.1 == 4 && p.2 > 0 && p.2 <= 5));
    assert_eq!(
        evs.last().unwrap(),
        &CastingEvent::ReadyForReview {
            new_characters: 2,
            merge_suggestions: 0
        }
    );
    assert_eq!(llm.requests().len(), 8);
    drop(runner);
    let p = Project::open(&path).unwrap();
    assert_eq!(
        p.casting_job().unwrap().unwrap().state,
        CastingState::PendingReview
    );
    assert_eq!(p.casting_drafts().unwrap().len(), 12);
    let first = &p.casting_drafts().unwrap()[0];
    assert_eq!(first.rule_candidate.as_deref(), Some("林舟"));
}

#[test]
fn pause_then_resume_continues_from_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8); // 2 批
    let fallback = auto_responder(&["林舟", "苏晴"]);
    let first = FakeLlm::scripted(vec![
        fallback(&dummy()),
        Ok(common::lines_json(&["林舟"; 4])),
        Err(LlmError::Network("断了".into())),
    ]);
    let (listener, rx) = events();
    let r = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(first),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    let evs = wait_terminal(&rx);
    match evs.last().unwrap() {
        CastingEvent::Paused { reason } => assert!(reason.contains("断了"), "{reason}"),
        e => panic!("应暂停：{e:?}"),
    }
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    {
        let p = Project::open(&path).unwrap();
        let job = p.casting_job().unwrap().unwrap();
        assert_eq!(job.state, CastingState::Paused);
        assert_eq!(job.cursor_batch, 1);
        assert_eq!(p.casting_drafts().unwrap().len(), 4, "第 1 批结果保留");
    }
    let second =
        Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, second.clone(), "fake", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last().unwrap(), CastingEvent::ReadyForReview { .. }),
        "{evs:?}"
    );
    assert_eq!(second.requests().len(), 2, "只跑剩下的 1 批");
    let first_progress = evs.iter().find_map(|e| match e {
        CastingEvent::Progress {
            done_batches,
            total_batches,
            ..
        } => Some((*done_batches, *total_batches)),
        _ => None,
    });
    assert_eq!(first_progress, Some((2, 2)));
    let p = Project::open(&path).unwrap();
    assert_eq!(p.casting_drafts().unwrap().len(), 8);
}

#[test]
fn resume_uses_saved_batch_size_and_context_even_after_a_crash() {
    for crash in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = make_book(dir.path(), 2, 8);
        let p = Project::open(&path).unwrap();
        let chapters = p.chapters().unwrap();
        let second = chapters[1].id;
        let first = FakeLlm::scripted(vec![
            Ok(common::roster_json(&["林舟", "苏晴"])),
            Ok(common::lines_json(&["林舟"; 4])),
            Err(LlmError::Network("断了".into())),
        ]);
        let (listener, rx) = events();
        let runner = CastingRunner::start(
            &path,
            CastingScope::Chapters(vec![second]),
            Arc::new(first),
            "fake",
            listener,
            SMALL,
        )
        .unwrap();
        assert!(matches!(
            wait_terminal(&rx).last(),
            Some(CastingEvent::Paused { .. })
        ));
        drop(runner);
        let before = p.casting_drafts().unwrap();
        assert_eq!(before.len(), 4);
        assert_eq!(
            saved_scope(&p.casting_job().unwrap().unwrap()),
            Some(CastingScope::Chapters(vec![second]))
        );
        // 范围外的朗读开关不能使局部任务失效。
        p.set_chapter_narrate(chapters[0].id, false).unwrap();
        if crash {
            p.update_casting_job(CastingState::Running, None, None)
                .unwrap();
        }
        drop(p);
        let llm =
            Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["苏晴", "林舟"])));
        let (listener, rx) = events();
        let changed = CastingConfig {
            batch_dialogue: if crash { 2 } else { 8 },
            context_lines: 0,
        };
        let (other, _) = events();
        assert!(
            CastingRunner::resume_in_scope(
                &path,
                llm.clone(),
                "fake",
                other,
                changed,
                Some(&CastingScope::Book)
            )
            .is_err(),
            "弹窗确认的范围与项目不同时不能续跑"
        );
        assert!(llm.requests().is_empty());
        let _runner = CastingRunner::resume_in_scope(
            &path,
            llm.clone(),
            "fake",
            listener,
            changed,
            Some(&CastingScope::Chapters(vec![second])),
        )
        .unwrap();
        let evs = wait_terminal(&rx);
        assert!(
            matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
            "{evs:?}"
        );
        assert!(evs.iter().any(|e| matches!(
            e,
            CastingEvent::Progress {
                done_batches: 2,
                total_batches: 2,
                ..
            }
        )));
        assert!(
            llm.requests()
                .iter()
                .any(|r| r.user.contains("第1章第3句话")),
            "仍须带上原计划的前文"
        );
        let p = Project::open(&path).unwrap();
        let drafts = p.casting_drafts().unwrap();
        assert_eq!(drafts.len(), 8);
        assert_eq!(drafts[..4], before);
        assert!(drafts[4..].iter().all(|d| d.batch_no == 1));
        assert!(
            drafts
                .iter()
                .all(|d| p.segment(d.segment_id).unwrap().chapter_id == second)
        );
        // 指定章节的任务不看朗读开关；改范围内的一句让本章待重选。
        p.set_chapter_narrate(second, false).unwrap();
        assert_eq!(p.casting_drafts().unwrap().len(), 8);
        let edited = drafts[0].segment_id;
        p.update_segment_text(edited, "“改过的一句。”").unwrap();
        let left = p.casting_drafts().unwrap();
        assert!(left.is_empty(), "本章台词依赖旧上下文");
        assert!(left.iter().all(|d| d.segment_id != edited));
        assert_eq!(p.casting_redo_chapters().unwrap(), vec![second]);
    }
}

#[test]
fn legacy_scope_without_progress_is_upgraded_before_first_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 8);
    let p = Project::open(&path).unwrap();
    let chapter = p.chapters().unwrap()[1].id;
    for scope in [CastingScope::Book, CastingScope::Chapters(vec![chapter])] {
        let raw = serde_json::to_string(&scope).unwrap();
        p.create_casting_job("fake", &raw).unwrap();
        assert_eq!(
            saved_scope(&p.casting_job().unwrap().unwrap()),
            Some(scope.clone())
        );
        let (listener, rx) = events();
        let llm = FakeLlm::scripted(vec![Err(LlmError::Network("断了".into()))]);
        let _runner = CastingRunner::resume(&path, Arc::new(llm), "fake", listener, SMALL).unwrap();
        assert!(matches!(
            wait_terminal(&rx).last(),
            Some(CastingEvent::Paused { .. })
        ));
        let job = p.casting_job().unwrap().unwrap();
        assert_eq!(saved_scope(&job), Some(scope));
        let plan: serde_json::Value = serde_json::from_str(&job.scope_json).unwrap();
        assert_eq!(plan["config"], serde_json::json!(SMALL));
        aw_casting::discard_casting(&p).unwrap();
    }
}

#[test]
fn legacy_cursor_or_incomplete_config_cannot_resume_by_guessing() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    for record in [
        r#""Book""#,
        r#"{"scope":"Book","config":{"batch_dialogue":4}}"#,
    ] {
        p.create_casting_job("fake", record).unwrap();
        p.update_casting_job(CastingState::Paused, Some((ch, 1)), None)
            .unwrap();
        let before = p.casting_job().unwrap();
        let expected = (record == r#""Book""#).then_some(CastingScope::Book);
        assert_eq!(saved_scope(before.as_ref().unwrap()), expected);
        let llm = Arc::new(FakeLlm::scripted(vec![]));
        let (listener, _rx) = events();
        let Err(err) = CastingRunner::resume(&path, llm.clone(), "fake", listener, SMALL) else {
            panic!("不能猜测旧批次的参数");
        };
        assert!(err.to_string().contains("分批参数"));
        assert_eq!(p.casting_job().unwrap(), before);
        assert!(llm.requests().is_empty());
        aw_casting::discard_casting(&p).unwrap();
    }
}

fn dummy() -> aw_cloud::LlmJsonRequest {
    aw_cloud::LlmJsonRequest {
        system: String::new(),
        user: String::new(),
        schema_name: String::new(),
        schema_json: "\"characters\"".into(),
        max_tokens: 0,
        temperature: 0.0,
        seed: None,
        quick: false,
    }
}

#[test]
fn pause_drops_in_flight_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let (listener, rx) = events();
    let r = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(HangingLlm),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    r.pause();
    assert!(matches!(
        wait_terminal(&rx).last().unwrap(),
        CastingEvent::Paused { .. }
    ));
}

#[test]
fn cancel_discards() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let (listener, rx) = events();
    let r = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(HangingLlm),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    r.cancel();
    assert_eq!(wait_terminal(&rx).last().unwrap(), &CastingEvent::Cancelled);
    std::thread::sleep(Duration::from_millis(100));
    let p = Project::open(&path).unwrap();
    assert!(p.casting_job().unwrap().is_none());
}

#[test]
fn second_start_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let (listener, _rx) = events();
    let _r = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(HangingLlm),
        "fake",
        listener.clone(),
        SMALL,
    )
    .unwrap();
    let again = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(HangingLlm),
        "fake",
        listener.clone(),
        SMALL,
    );
    assert!(matches!(again, Err(CastingError::Busy(_))));
    let again = CastingRunner::resume(&path, Arc::new(HangingLlm), "fake", listener, SMALL);
    assert!(matches!(again, Err(CastingError::Busy(_))));
}

#[test]
fn stale_running_reads_as_paused() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let p = Project::open(&path).unwrap();
    let scope = serde_json::to_string(&CastingScope::Book).unwrap();
    p.create_casting_job("fake", &scope).unwrap();
    // 没有任务线程持锁：读成已暂停，可以续跑
    assert_eq!(job_status(&p).unwrap().unwrap().state, CastingState::Paused);
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm, "fake", listener, SMALL).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last().unwrap(),
        CastingEvent::ReadyForReview { .. }
    ));
}

#[test]
fn resume_without_job_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let (listener, _rx) = events();
    let r = CastingRunner::resume(&path, Arc::new(HangingLlm), "fake", listener, SMALL);
    assert!(matches!(r, Err(CastingError::NothingToResume)));
}

#[test]
fn no_dialogue_goes_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::book_from_text(dir.path(), "第一章 开始\n\n只有旁白。\n\n还是旁白。\n");
    let llm = Arc::new(FakeLlm::scripted(vec![]));
    let (listener, rx) = events();
    let _r = CastingRunner::start(
        &path,
        CastingScope::Book,
        llm.clone(),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    assert_eq!(
        wait_terminal(&rx).last().unwrap(),
        &CastingEvent::ReadyForReview {
            new_characters: 0,
            merge_suggestions: 0
        }
    );
    assert!(llm.requests().is_empty());
}

#[test]
fn chapter_scope_only_casts_those_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 2);
    let second = Project::open(&path).unwrap().chapters().unwrap()[1].id;
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r = CastingRunner::start(
        &path,
        CastingScope::Chapters(vec![second]),
        llm,
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    wait_terminal(&rx);
    let p = Project::open(&path).unwrap();
    let ids: Vec<i64> = p
        .segments(second, 0, 100)
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    assert!(
        p.casting_drafts()
            .unwrap()
            .iter()
            .all(|d| ids.contains(&d.segment_id))
    );
    assert_eq!(p.casting_drafts().unwrap().len(), 2);
}

#[test]
fn review_lists_characters_and_counts() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(Box::new(
        |req: &aw_cloud::LlmJsonRequest| {
            if req.schema_json.contains("\"characters\"") {
                return Ok(common::roster_json(&["林舟", "苏晴"]));
            }
            Ok(common::lines_json(&["林舟", "苏晴", "林舟", "未知"]))
        },
    )));
    let (listener, rx) = events();
    let _r = CastingRunner::start(
        &path,
        CastingScope::Book,
        llm,
        "fake",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    wait_terminal(&rx);
    let p = Project::open(&path).unwrap();
    let r = aw_casting::review(&p).unwrap();
    let names: Vec<_> = r
        .characters
        .iter()
        .map(|c| (c.name.as_str(), c.line_count))
        .collect();
    assert_eq!(names, vec![("林舟", 2), ("苏晴", 1)]);
    assert!(
        r.characters
            .iter()
            .all(|c| c.existing_id.is_none() && c.sample_segment_id.is_some())
    );
    assert_eq!(r.unknown_lines, 1);
}

#[test]
fn lock_is_released_before_terminal_event() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let runner =
        CastingRunner::start(&path, CastingScope::Book, llm, "fake", listener, SMALL).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::ReadyForReview { .. })
    ));
    // runner 还活着、线程可能还没退出：收到事件时锁必须已经放掉
    let project = Project::open(&path).unwrap();
    aw_casting::discard_casting(&project).expect("收到待审核事件就能放弃");
    drop(runner);
}

#[test]
fn mutual_alias_suggestion_survives_persistence() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8); // 2 批
    let rosters = AtomicUsize::new(0);
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(Box::new(
        move |req: &aw_cloud::LlmJsonRequest| {
            if req.schema_json.contains("\"characters\"") {
                // 第 2 批：LLM 说林舟又叫苏晴 → 两个已有条目都命中，进合并建议
                return Ok(if rosters.fetch_add(1, Ordering::SeqCst) == 0 {
                    common::roster_json(&["林舟", "苏晴"])
                } else {
                    r#"{"characters":[{"name":"林舟","aliases":["苏晴"],"gender":"male","age":"adult","description":""}]}"#.to_string()
                });
            }
            let n: usize = req
                .schema_json
                .split("\"minItems\":")
                .nth(1)
                .and_then(|s| s.split(',').next())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            Ok(common::lines_json(&vec!["林舟"; n]))
        },
    )));
    let (listener, rx) = events();
    let _r = CastingRunner::start(&path, CastingScope::Book, llm, "fake", listener, SMALL).unwrap();
    let Some(CastingEvent::ReadyForReview {
        merge_suggestions, ..
    }) = wait_terminal(&rx).last().cloned()
    else {
        panic!("没有跑到待审核");
    };
    let p = Project::open(&path).unwrap();
    let r = aw_casting::review(&p).unwrap();
    let pair = ("苏晴".to_string(), "林舟".to_string());
    assert!(
        r.merge_suggestions.contains(&pair),
        "{:?}",
        r.merge_suggestions
    );
    assert_eq!(
        merge_suggestions as usize,
        r.merge_suggestions.len(),
        "事件计数与审核一致"
    );
}

#[test]
fn corrupt_scope_is_not_widened_to_book() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 3);
    let p = Project::open(&path).unwrap();
    p.create_casting_job("fake", "{}").unwrap();
    let llm = Arc::new(FakeLlm::scripted(vec![]));
    let (listener, _rx) = events();
    let Err(err) = CastingRunner::resume(&path, llm.clone(), "fake", listener, SMALL) else {
        panic!("范围损坏时应报错");
    };
    assert!(
        matches!(
            err,
            CastingError::Project(aw_project::ProjectError::Invalid(_))
        ),
        "{err:?}"
    );
    assert!(llm.requests().is_empty(), "不能静默扩大成整本书去跑");
}

/// 终审 M-1：整书范围只取朗读章（与导入时的台词统计同口径），“默认不朗读”的章不发给 LLM。
#[test]
fn book_scope_skips_chapters_not_narrated() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 6); // 每章 2 批
    {
        let p = Project::open(&path).unwrap();
        let second = p.chapters().unwrap()[1].id;
        p.set_chapter_narrate(second, false).unwrap();
    }
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _runner = CastingRunner::start(
        &path,
        CastingScope::Book,
        llm.clone(),
        "fake",
        listener,
        SMALL,
    )
    .unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    // 只跑第一章的 2 批（每批两步）
    assert_eq!(llm.requests().len(), 4);
}
