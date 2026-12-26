// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 只访问回环假服务，核对从 HTTP 到 FFI 的计量和分层缓存。
#[path = "../../aw-cloud/tests/common/mod.rs"]
mod http;
use aw_ffi::{
    CastingEvent, CastingListener, CastingRunner, CastingScope, OpenAiCompatConfig, Project,
    SecretStore, openai_compatible_engine,
};
use http::{FakeServer, Reply};
use std::sync::{Arc, atomic::AtomicBool, mpsc};
use std::time::Duration;

struct NoKey;
impl SecretStore for NoKey {
    fn get_secret(&self, _name: String) -> Option<String> {
        panic!("回环假服务不能读取密钥")
    }
}
struct Events(mpsc::Sender<CastingEvent>);
impl CastingListener for Events {
    fn on_event(&self, e: CastingEvent) {
        let _ = self.0.send(e);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metering_and_corrupt_layers_through_ffi() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("书.txt");
    std::fs::write(&src, "第1章 开始\n\n林舟说：“第一句话。”\n\n").unwrap();
    let dest = dir.path().join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Flat,
        language: None,
    };
    aw_project::create_project(
        &aw_import::open_source(&src).unwrap(),
        &dest,
        &opts,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    let p = Project::open(dest.to_string_lossy().into_owned()).unwrap();
    let roster = Reply::content(
        r#"{"characters":[{"name":"林舟","aliases":[],"gender":"male","age":"adult","description":""}]}"#,
    );
    let lines = Reply::content(
        r#"{"lines":[{"speaker":"林舟","emotion":"neutral","intensity":0.5,"confidence":0.9}]}"#,
    );
    let server=FakeServer::start(vec![
        Reply::json(422,"json_schema"),
        Reply::json(429,"{}").header("Retry-After","0"),
        roster.clone(),
        Reply::json(200,r#"{"usage":{"prompt_tokens":7,"completion_tokens":0,"total_tokens":7},"choices":[{"finish_reason":"length"}]}"#),
        lines.clone(),lines,roster,
    ]).await;
    let cfg = OpenAiCompatConfig {
        base_url: server.base_url.clone(),
        model: "test".into(),
        api_key_name: None,
        timeout_ms: 2000,
        reasoning_effort: None,
        disable_thinking: false,
        parallel: 1,
    };
    let engine = openai_compatible_engine(cfg, Arc::new(NoKey)).unwrap();
    let run = || {
        let (tx, rx) = mpsc::channel();
        let r = CastingRunner::start(
            p.clone(),
            CastingScope::Book,
            engine.clone(),
            "离线测试".into(),
            Arc::new(Events(tx)),
        )
        .unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                CastingEvent::ReadyForReview { .. } => break,
                CastingEvent::Progress { .. } => {}
                e => panic!("{e:?}"),
            }
        }
        r
    };
    let runner = run();
    let m = runner.metrics();
    assert_eq!(
        (
            m.logical_calls,
            m.http_requests,
            m.retries,
            m.http_retries,
            m.mode_downgrades
        ),
        (3, 5, 1, 1, 1)
    );
    assert_eq!(
        (m.total_tokens, m.completion_tokens, m.usage_missing),
        (Some(7), Some(0), 4)
    );
    assert_eq!(
        m.request_chars,
        server
            .requests()
            .iter()
            .map(|r| r.body.chars().count() as u64)
            .sum::<u64>()
    );
    assert_eq!(runner.batch_metrics()[0].metrics.http_requests, 5);
    assert_eq!(m.first_scene_audible_ms, None);
    runner.mark_audible(false);
    let first = runner.metrics().first_scene_audible_ms;
    assert!(first.is_some());
    runner.mark_audible(false);
    assert_eq!(runner.metrics().first_scene_audible_ms, first);
    assert_eq!(runner.metrics().first_chapter_audible_ms, None);
    p.discard_casting().unwrap();
    let db = rusqlite::Connection::open(dest.join("project.sqlite")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE casting_result_cache SET response='{}' WHERE stage='casting_lines'",
            []
        )
        .unwrap(),
        1
    );
    let second = run().metrics();
    assert_eq!(
        (
            second.http_requests,
            second.roster_hits,
            second.line_requests
        ),
        (1, 1, 1)
    );
    assert_eq!(second.total_tokens, None);
    p.discard_casting().unwrap();
    assert_eq!(
        db.execute(
            "UPDATE casting_result_cache SET saved_at=0 WHERE stage='casting_roster'",
            []
        )
        .unwrap(),
        1
    );
    let third = run().metrics();
    assert_eq!(
        (third.http_requests, third.roster_requests, third.line_hits),
        (1, 1, 1)
    );
    assert_eq!(server.requests().len(), 7);
}
