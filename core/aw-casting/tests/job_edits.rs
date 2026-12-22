// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务期间编辑正文 / 朗读范围：只让所在章失效、旧答案被拒绝、局部重算；续跑换模型可见。

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aw_casting::{CastingConfig, CastingEvent, CastingListener, CastingRunner, CastingScope};
use aw_cloud::LlmError;
use aw_project::{CastingState, Project};
use common::{FakeLlm, auto_responder, events, make_book, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 4,
    context_lines: 2,
};

/// 按正文找台词句。
fn dialogue_with(p: &Project, needle: &str) -> aw_project::SegmentInfo {
    p.chapters()
        .unwrap()
        .iter()
        .flat_map(|c| p.segments(c.id, 0, 1000).unwrap())
        .find(|s| s.kind == aw_project::SegmentKind::Dialogue && s.text_raw.contains(needle))
        .unwrap()
}

fn dialogue_ids_in(p: &Project, chapter: i64) -> Vec<i64> {
    p.segments(chapter, 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == aw_project::SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect()
}

/// 回归：请求在飞时同章被改（改掉一句，新句可能复用旧 ID）。旧答案整批拒绝，
/// 任务不作废，按新正文把这一章重新分批补跑，其他章照常。
#[test]
fn edit_during_request_rejects_stale_batch_and_recasts_only_that_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 8); // 每章 2 批
    let edited = Arc::new(AtomicBool::new(false));
    let auto = auto_responder(&["林舟", "苏晴"]);
    let (flag, book) = (edited.clone(), path.clone());
    let llm = Arc::new(
        FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
            let stale = !req.schema_json.contains("\"characters\"")
                && req.user.contains("第0章第5句话")
                && !flag.swap(true, Ordering::SeqCst);
            if !stale {
                return auto(req);
            }
            // 模拟用户在另一个窗口改正文：这一批的旧答案回来时必须被拒绝
            let p = Project::open(&book).unwrap();
            let seg = dialogue_with(&p, "第0章第5句话");
            p.update_segment_text(seg.id, "“我改了这一句。”").unwrap();
            Ok(common::lines_json(&["苏晴"; 4]))
        })),
    );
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
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    assert!(edited.load(Ordering::SeqCst));
    // 已完成的首批从缓存重建，只有改动的第二批重新发送。
    assert_eq!(llm.requests().len(), 10);
    assert_eq!(
        llm.requests()
            .iter()
            .filter(|r| r.user.contains("第0章第0句话"))
            .count(),
        2
    );
    assert_eq!(
        llm.requests()
            .iter()
            .filter(|r| r.user.contains("我改了这一句"))
            .count(),
        2
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(
        p.casting_job().unwrap().unwrap().state,
        CastingState::PendingReview
    );
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 16);
    assert!(
        drafts
            .iter()
            .all(|d| d.speaker_name.as_deref() == Some("林舟")),
        "过期批的答案不能落库"
    );
    let new = dialogue_with(&p, "我改了这一句");
    assert!(
        drafts.iter().any(|d| d.segment_id == new.id),
        "新句按新正文重选"
    );
}

/// 回归：暂停后改了游标所在章（改变分批边界）再续跑。旧游标不能用在新分批上：
/// 这一章整章补跑，已跑完的章不重跑，还没跑的章照常。
#[test]
fn resume_after_editing_batch_boundary_recasts_that_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 2, 8);
    let first = FakeLlm::scripted(vec![
        Ok(common::roster_json(&["林舟", "苏晴"])),
        Ok(common::lines_json(&["苏晴"; 4])),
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
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    let p = Project::open(&path).unwrap();
    let ch0 = p.chapters().unwrap()[0].id;
    assert_eq!(p.casting_job().unwrap().unwrap().cursor_batch, 1);
    // 一句拆成三句台词：第 0 章从 8 句变 10 句，第 2 批的起点后移
    let seg = dialogue_with(&p, "第0章第1句话");
    p.update_segment_text(seg.id, "“第一句。”“插进来的一句。”“又一句。”")
        .unwrap();
    assert_eq!(p.casting_redo_chapters().unwrap(), vec![ch0]);
    assert!(
        p.casting_drafts().unwrap().is_empty(),
        "改章的草稿应全部清空"
    );
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "fake", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    // 第 1 章 2 批 + 第 0 章按 10 句重新分成 3 批
    assert_eq!(llm.requests().len(), 10);
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 18);
    let ch0_ids = dialogue_ids_in(&p, ch0);
    assert_eq!(ch0_ids.len(), 10);
    for id in ch0_ids {
        let d = drafts.iter().find(|d| d.segment_id == id).unwrap();
        assert_eq!(d.speaker_name.as_deref(), Some("林舟"), "整章按新正文重选");
    }
}

/// 暂停时关掉游标所在章的朗读：只删这章草稿，续跑从下一章接着跑，不从头重来。
#[test]
fn turning_off_cursor_chapter_continues_with_next_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 3, 8);
    let failed = Arc::new(AtomicBool::new(false));
    let auto = auto_responder(&["林舟", "苏晴"]);
    let flag = failed.clone();
    let first = FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
        if req.user.contains("第1章第4句话") && !flag.swap(true, Ordering::SeqCst) {
            return Err(LlmError::Network("断了".into()));
        }
        auto(req)
    }));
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
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    let p = Project::open(&path).unwrap();
    let chapters: Vec<i64> = p.chapters().unwrap().iter().map(|c| c.id).collect();
    let job = p.casting_job().unwrap().unwrap();
    assert_eq!(
        (job.cursor_chapter, job.cursor_batch),
        (Some(chapters[1]), 1)
    );
    p.set_chapter_narrate(chapters[1], false).unwrap();
    assert_eq!(p.casting_drafts().unwrap().len(), 8, "只删第 1 章的草稿");
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "fake", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    assert_eq!(llm.requests().len(), 4, "只跑第 2 章的 2 批");
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 16);
    let ch1 = dialogue_ids_in(&p, chapters[1]);
    assert!(drafts.iter().all(|d| !ch1.contains(&d.segment_id)));
}

/// 指定步骤第一次请求在飞时，从另一个连接修改项目。返回前等到任务进入待审核。
fn run_with_edit(
    p: &Project,
    scope: CastingScope,
    step: &'static str,
    edit: impl Fn(&Project) -> Result<(), LlmError> + Send + Sync + 'static,
) -> Arc<FakeLlm> {
    let book = p.path().to_owned();
    let first = AtomicBool::new(true);
    let auto = auto_responder(&["林舟", "苏晴"]);
    let llm = Arc::new(
        FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
            if req.schema_name == step && first.swap(false, Ordering::SeqCst) {
                edit(&Project::open(&book).unwrap())?;
            }
            auto(req)
        })),
    );
    let (listener, rx) = events();
    let _runner =
        CastingRunner::start(p.path(), scope, llm.clone(), "fake", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    assert_eq!(
        p.casting_job().unwrap().unwrap().state,
        CastingState::PendingReview
    );
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    llm
}

#[test]
fn book_skips_chapter_disabled_before_its_first_batch() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&make_book(dir.path(), 2, 4)).unwrap();
    let second = p.chapters().unwrap()[1].id;
    let llm = run_with_edit(&p, CastingScope::Book, "casting_roster", move |editor| {
        editor.set_chapter_narrate(second, false).unwrap();
        Ok(())
    });
    assert!(llm.requests().iter().all(|r| !r.user.contains("第1章第")));
    let excluded = dialogue_ids_in(&p, second);
    let drafts = p.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 4);
    assert!(drafts.iter().all(|d| !excluded.contains(&d.segment_id)));

    // 待审核后重新打开这一章，沿用原任务只补新开的章。
    p.set_chapter_narrate(second, true).unwrap();
    assert_eq!(p.casting_redo_chapters().unwrap(), [second]);
    let (listener, rx) = events();
    let resumed =
        Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let _runner =
        CastingRunner::resume(p.path(), resumed.clone(), "fake", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    assert_eq!(resumed.requests().len(), 2);
    assert!(
        resumed
            .requests()
            .iter()
            .all(|r| r.user.contains("第1章第"))
    );
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    assert_eq!(p.casting_drafts().unwrap().len(), 8);
}

#[test]
fn book_finishes_newly_enabled_chapter_before_review() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&make_book(dir.path(), 2, 4)).unwrap();
    let second = p.chapters().unwrap()[1].id;
    p.set_chapter_narrate(second, false).unwrap();
    let llm = run_with_edit(&p, CastingScope::Book, "casting_roster", move |editor| {
        editor.set_chapter_narrate(second, true).unwrap();
        Ok(())
    });
    assert_eq!(llm.requests().len(), 4, "已完成的章不重复发送");
    assert_eq!(p.casting_drafts().unwrap().len(), 8);
}

#[test]
fn disabling_current_chapter_blocks_second_step_and_invalid_output_retry() {
    for (step, retry, sent) in [
        ("casting_roster", false, 1),
        ("casting_roster", true, 1),
        ("casting_lines", false, 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let p = Project::open(&make_book(dir.path(), 1, 4)).unwrap();
        let id = p.chapters().unwrap()[0].id;
        let llm = run_with_edit(&p, CastingScope::Book, step, move |editor| {
            editor.set_chapter_narrate(id, false).unwrap();
            if retry {
                return Err(LlmError::InvalidOutput("模拟截断".into()));
            }
            Ok(())
        });
        assert_eq!(llm.requests().len(), sent);
        assert!(p.casting_drafts().unwrap().is_empty());
        assert!(p.casting_draft_characters().unwrap().is_empty());
        assert_eq!(p.casting_job().unwrap().unwrap().cursor_chapter, None);
    }
}

#[test]
fn edited_text_is_not_sent_again_in_the_second_step() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&make_book(dir.path(), 1, 4)).unwrap();
    let llm = run_with_edit(&p, CastingScope::Book, "casting_roster", |editor| {
        let seg = dialogue_with(editor, "第0章第0句话");
        editor
            .update_segment_text(seg.id, "“修改后的台词。”")
            .unwrap();
        Ok(())
    });
    let requests = llm.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[1..]
            .iter()
            .all(|r| r.user.contains("修改后的台词"))
    );
    assert_eq!(p.casting_drafts().unwrap().len(), 4);
}

#[test]
fn explicit_chapter_stays_in_scope_when_narration_is_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(&make_book(dir.path(), 2, 4)).unwrap();
    let second = p.chapters().unwrap()[1].id;
    let llm = run_with_edit(
        &p,
        CastingScope::Chapters(vec![second]),
        "casting_roster",
        move |editor| {
            editor.set_chapter_narrate(second, false).unwrap();
            Ok(())
        },
    );
    assert!(llm.requests().iter().all(|r| r.user.contains("第1章第")));
    assert!(!p.chapters().unwrap()[1].narrate);
    assert_eq!(p.casting_drafts().unwrap().len(), 4);
}

/// 最后一批落库后立刻关掉再打开朗读。章列表与原来相同，仍须等补跑完成才能发布。
#[test]
fn redo_after_last_progress_blocks_review_even_if_scope_is_unchanged() {
    struct Toggle {
        book: std::path::PathBuf,
        first: AtomicBool,
        sink: Arc<common::Events>,
    }
    impl CastingListener for Toggle {
        fn on_event(&self, event: CastingEvent) {
            if matches!(event, CastingEvent::Progress { .. })
                && self.first.swap(false, Ordering::SeqCst)
            {
                let editor = Project::open(&self.book).unwrap();
                let id = editor.chapters().unwrap()[0].id;
                editor.set_chapter_narrate(id, false).unwrap();
                editor.set_chapter_narrate(id, true).unwrap();
                assert_eq!(editor.casting_redo_chapters().unwrap(), [id]);
            }
            self.sink.on_event(event);
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 4);
    let (sink, rx) = events();
    let listener = Arc::new(Toggle {
        book: path.clone(),
        first: AtomicBool::new(true),
        sink,
    });
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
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
    let p = Project::open(&path).unwrap();
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    assert_eq!(p.casting_drafts().unwrap().len(), 4);
    assert_eq!(
        llm.requests().len(),
        2,
        "重新打开后草稿撤下，原输入仍可复用两步缓存"
    );
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, CastingEvent::Progress { .. }))
            .count(),
        2
    );
}

/// 续跑时换了模型：任务的引擎标签记下前后两个，界面能看出草稿是混合结果。
#[test]
fn resume_with_another_engine_marks_job_as_mixed() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 8);
    let first = FakeLlm::scripted(vec![
        Ok(common::roster_json(&["林舟", "苏晴"])),
        Ok(common::lines_json(&["林舟"; 4])),
        Err(LlmError::Network("断了".into())),
    ]);
    let (listener, rx) = events();
    let r = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(first),
        "模型甲",
        listener,
        SMALL,
    )
    .unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    let p = Project::open(&path).unwrap();
    assert!(!aw_casting::mixed_engines(
        &p.casting_job().unwrap().unwrap()
    ));
    // 同一个模型续跑不算混合
    let fail = || {
        Arc::new(FakeLlm::scripted(vec![Err(LlmError::Network(
            "又断了".into(),
        ))]))
    };
    let (listener, rx) = events();
    let r =
        CastingRunner::resume_with_engine(&path, fail(), "模型甲", listener, SMALL, None).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(p.casting_job().unwrap().unwrap().engine, "模型甲");
    let (listener, rx) = events();
    let r =
        CastingRunner::resume_with_engine(&path, fail(), "模型乙", listener, SMALL, None).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    std::thread::sleep(Duration::from_millis(100));
    let job = p.casting_job().unwrap().unwrap();
    assert!(aw_casting::mixed_engines(&job));
    assert!(
        job.engine.contains("模型甲") && job.engine.contains("模型乙"),
        "{}",
        job.engine
    );
    // 换回用过的模型不重复记
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_fallback(auto_responder(&["林舟", "苏晴"])));
    let (listener, rx) = events();
    let _r =
        CastingRunner::resume_with_engine(&path, llm, "模型甲", listener, SMALL, None).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::ReadyForReview { .. })
    ));
    assert_eq!(p.casting_job().unwrap().unwrap().engine, job.engine);
}
