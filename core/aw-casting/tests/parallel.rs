// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 几章同时判：结果与一章一章判相同，限流会降速，命令、出错、改正文、崩溃都收得住。
mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aw_casting::{CastingConfig, CastingEvent, CastingRunner, CastingScope, review};
use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};
use aw_project::Project;
use common::reader::Truth;
use common::{FakeLlm, book_from_text, events, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 2,
    context_lines: 2,
};
const CHAPTERS: usize = 6;

type Hook = Box<dyn Fn(usize, usize, &LlmJsonRequest) -> Option<LlmError> + Send + Sync>;

/// 每个判台词的请求都要等一会儿；`hook` 收到（第几个请求，当前在飞数，请求），可让它失败。
struct Slow {
    inner: FakeLlm,
    parallel: usize,
    flying: AtomicUsize,
    most: AtomicUsize,
    sent: AtomicUsize,
    after_limit: Mutex<Vec<usize>>,
    hook: Hook,
}

struct Landed<'a>(&'a AtomicUsize);
impl Drop for Landed<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

impl Slow {
    fn new(parallel: usize, hook: Hook) -> Arc<Self> {
        Arc::new(Self {
            inner: FakeLlm::reading(Truth::people(&["韩蒙", "江勤"])),
            parallel,
            flying: Default::default(),
            most: Default::default(),
            sent: Default::default(),
            after_limit: Default::default(),
            hook,
        })
    }
    fn calm(parallel: usize) -> Arc<Self> {
        Self::new(parallel, Box::new(|_, _, _| None))
    }
}

#[async_trait::async_trait]
impl LlmEngine for Slow {
    async fn complete_json(&self, req: LlmJsonRequest) -> Result<String, LlmError> {
        if req.schema_name.starts_with("dossier_") {
            return self.inner.complete_json(req).await;
        }
        let n = self.sent.fetch_add(1, SeqCst);
        let flying = self.flying.fetch_add(1, SeqCst) + 1;
        let _landed = Landed(&self.flying);
        self.most.fetch_max(flying, SeqCst);
        self.after_limit.lock().unwrap().push(flying);
        // 先发的后回，打乱完成顺序
        tokio::time::sleep(Duration::from_millis(if n.is_multiple_of(2) {
            12
        } else {
            4
        }))
        .await;
        match (self.hook)(n, flying, &req) {
            Some(e) => Err(e),
            None => self.inner.complete_json(req).await,
        }
    }
    fn parallel(&self) -> usize {
        self.parallel
    }
}

/// 每章三批，内容各不相同，夹着当场的少年和新人。
fn book(dir: &Path) -> PathBuf {
    let text: String = (1..=CHAPTERS)
        .map(|i| {
            format!(
                "第{i}章 第{i}章\n\n韩蒙说：“走{i}。”\n\n江勤说：“好{i}。”\n\n大家看着韩蒙和江勤。\n\n\
                 少年说：“让开{i}。”\n\n韩蒙说：“不{i}。”\n\n赵乙说：“我来{i}。”\n\n江勤说：“坐{i}。”\n\n"
            )
        })
        .collect();
    book_from_text(dir, &text)
}

fn state(path: &Path) -> String {
    let p = Project::open(path).unwrap();
    let r = review(&p).unwrap();
    format!(
        "{:#?}\n{:#?}\n{:#?}",
        p.casting_drafts().unwrap(),
        r.characters,
        r.merge_suggestions
    )
}

fn start(path: &Path, llm: Arc<Slow>) -> (CastingRunner, std::sync::mpsc::Receiver<CastingEvent>) {
    let (listener, rx) = events();
    let r = CastingRunner::start(path, CastingScope::Book, llm, "模型甲", listener, SMALL).unwrap();
    (r, rx)
}

fn resume(path: &Path, llm: Arc<Slow>) -> Vec<CastingEvent> {
    let (listener, rx) = events();
    let _r = CastingRunner::resume(path, llm, "模型甲", listener, SMALL).unwrap();
    wait_terminal(&rx)
}

fn ready(evs: &[CastingEvent]) {
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
}

fn paused(evs: &[CastingEvent], why: &str) {
    assert!(
        matches!(evs.last(), Some(CastingEvent::Paused { reason }) if reason.contains(why)),
        "{evs:?}"
    );
}

fn progress(evs: &[CastingEvent]) -> Vec<(u32, u32)> {
    evs.iter()
        .filter_map(|e| match e {
            CastingEvent::Progress {
                done_batches,
                total_batches,
                ..
            } => Some((*done_batches, *total_batches)),
            _ => None,
        })
        .collect()
}

/// 一章一章判的结果。
fn reference() -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path());
    let (r, rx) = start(&path, Slow::calm(1));
    ready(&wait_terminal(&rx));
    drop(r);
    state(&path)
}

#[test]
fn one_two_or_three_chapters_at_once_give_the_same_result() {
    let expected = reference();
    for n in [1, 2, 3, 9] {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path());
        let llm = Slow::calm(n);
        let (_r, rx) = start(&path, llm.clone());
        let evs = wait_terminal(&rx);
        ready(&evs);
        assert_eq!(state(&path), expected, "同时 {n} 章");
        assert_eq!(llm.most.load(SeqCst), n.min(3), "最多三个");
        let p = progress(&evs);
        assert!(p.is_sorted(), "{p:?}");
        assert_eq!(*p.last().unwrap(), (18, 18));
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
    }
}

#[test]
fn being_limited_drops_to_one_for_the_rest_of_the_job() {
    let expected = reference();
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path());
    let llm = Slow::new(
        3,
        Box::new(|n, _, _| (n == 4).then_some(LlmError::RateLimited { retry_after_ms: 0 })),
    );
    let (_r, rx) = start(&path, llm.clone());
    ready(&wait_terminal(&rx));
    assert_eq!(state(&path), expected);
    let flying = llm.after_limit.lock().unwrap().clone();
    // 另两章把手上那一批判完（每批至多三次请求）才让出
    assert!(flying[5 + 2 * 3..].iter().all(|n| *n == 1), "{flying:?}");
}

/// 限流往往同时打中所有在飞的请求：降到一章后都要再试，不能直接暂停。
#[test]
fn requests_limited_together_are_all_tried_again_one_at_a_time() {
    let expected = reference();
    for n in [2, 3] {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path());
        let llm = Slow::new(
            n,
            Box::new(move |i, _, _| (i < n).then_some(LlmError::RateLimited { retry_after_ms: 0 })),
        );
        let (_r, rx) = start(&path, llm.clone());
        ready(&wait_terminal(&rx));
        assert_eq!(state(&path), expected);
        let flying = llm.after_limit.lock().unwrap().clone();
        assert!(flying[n..].iter().all(|x| *x == 1), "{flying:?}");
    }
}

/// 任务运行中改名：请求照常，结果里全书都用新名字，锁也不挡用户。
#[test]
fn renaming_a_person_while_chapters_are_in_flight_is_kept() {
    for n in [1, 3] {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path());
        let (at, seen) = (path.clone(), AtomicUsize::new(0));
        let llm = Slow::new(
            n,
            Box::new(move |_, _, _| {
                if seen.fetch_add(1, SeqCst) == 4 {
                    let p = Project::open(&at).unwrap();
                    let who = aw_casting::dossier(&p).unwrap().people;
                    let id = who.iter().find(|x| x.name == "韩蒙").unwrap().id;
                    aw_casting::rename_person(&p, id, "韩大人").unwrap();
                }
                None
            }),
        );
        let (_r, rx) = start(&path, llm);
        ready(&wait_terminal(&rx));
        let p = Project::open(&path).unwrap();
        let shown = review(&p).unwrap().characters;
        let han: Vec<_> = shown
            .iter()
            .filter(|c| ["韩大人", "韩蒙"].contains(&c.name.as_str()))
            .collect();
        assert_eq!(han.len(), 1, "{shown:?}");
        assert_eq!((han[0].name.as_str(), han[0].line_count), ("韩大人", 12));
    }
}

#[test]
fn still_limited_alone_pauses_once_and_can_go_on() {
    let expected = reference();
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path());
    let llm = Slow::new(
        3,
        Box::new(|n, _, _| (n >= 5).then_some(LlmError::RateLimited { retry_after_ms: 0 })),
    );
    let (r, rx) = start(&path, llm);
    paused(&wait_terminal(&rx), "限流");
    assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
    drop(r);
    ready(&resume(&path, Slow::calm(2)));
    assert_eq!(state(&path), expected);
}

#[test]
fn an_error_in_one_chapter_stops_all_and_resumes_from_what_was_saved() {
    let expected = reference();
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path());
    let llm = Slow::new(
        3,
        Box::new(|n, _, _| (n == 9).then_some(LlmError::Network("断线".into()))),
    );
    let (r, rx) = start(&path, llm.clone());
    paused(&wait_terminal(&rx), "断线");
    assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
    assert_eq!(llm.flying.load(SeqCst), 0, "其余请求也停了");
    drop(r);
    let saved = Project::open(&path).unwrap().casting_plan_len().unwrap();
    assert!(saved > 0);
    let again = Slow::calm(2);
    ready(&resume(&path, again.clone()));
    assert_eq!(state(&path), expected);
    // 每批至多三次（一次判定不成再走两步），存下的批不重发
    assert!(again.sent.load(SeqCst) <= (18 - saved as usize) * 3);
}

#[test]
fn pause_and_cancel_drop_every_request_in_flight() {
    let expected = reference();
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path());
        let llm = Slow::calm(3);
        let (r, rx) = start(&path, llm.clone());
        // 等第一批存下
        while !matches!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            CastingEvent::Progress { .. }
        ) {}
        if cancel {
            r.cancel();
            assert_eq!(wait_terminal(&rx).last(), Some(&CastingEvent::Cancelled));
        } else {
            r.pause();
            paused(&wait_terminal(&rx), "已暂停");
        }
        assert_eq!(llm.flying.load(SeqCst), 0);
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        drop(r);
        if cancel {
            assert!(
                Project::open(&path)
                    .unwrap()
                    .casting_job()
                    .unwrap()
                    .is_none_or(|j| j.state == aw_project::CastingState::Idle)
            );
        } else {
            ready(&resume(&path, Slow::calm(3)));
            assert_eq!(state(&path), expected);
        }
    }
}

#[test]
fn editing_a_chapter_in_flight_only_redoes_that_chapter() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path());
    let p = Project::open(&path).unwrap();
    let third = p.chapters().unwrap()[2].id;
    let line = p
        .segments(third, 0, 99)
        .unwrap()
        .into_iter()
        .find(|s| s.text_raw.contains("不3"))
        .unwrap()
        .id;
    drop(p);
    let at = path.clone();
    let done = AtomicUsize::new(0);
    let llm = Slow::new(
        3,
        Box::new(move |_, _, req| {
            // 第 3 章的请求在路上时改这一章
            if req.user.contains("走3") && done.fetch_add(1, SeqCst) == 0 {
                Project::open(&at)
                    .unwrap()
                    .update_segment_text(line, "“改过了。”")
                    .unwrap();
            }
            None
        }),
    );
    let (_r, rx) = start(&path, llm.clone());
    ready(&wait_terminal(&rx));
    let p = Project::open(&path).unwrap();
    let drafted: BTreeSet<i64> = p
        .casting_drafts()
        .unwrap()
        .iter()
        .map(|d| d.segment_id)
        .collect();
    let edited = p
        .segments(third, 0, 99)
        .unwrap()
        .into_iter()
        .find(|s| s.text_raw.contains("改过了"))
        .unwrap();
    assert!(drafted.contains(&edited.id), "改过的那句也判了");
    assert_eq!(drafted.len(), CHAPTERS * 6);
    assert!(p.casting_redo_chapters().unwrap().is_empty());
    // 除第 3 章外，同样的请求没有发过第二次
    let sent: Vec<_> = llm
        .inner
        .requests()
        .into_iter()
        .filter(|r| {
            !r.user.contains("走3") && !r.user.contains("让开3") && !r.user.contains("我来3")
        })
        .map(|r| r.schema_name + &r.schema_json + &r.user)
        .collect();
    let unique: BTreeSet<_> = sent.iter().collect();
    assert_eq!(sent.len(), unique.len(), "别的章不重发");
}
