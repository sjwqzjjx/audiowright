// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI 云端计费：永久拒绝、鉴权失败、响应丢失、混合退避、发出后取消、跨会话核账、
//! 进程退出时的扣款保护；以及 LLM 用量经 FFI trait 转发。

mod cloud_common;

use std::time::{Duration, Instant};

use aw_ffi::{CoreEvent, Project, SegmentKind};

use cloud_common::fake_http::{FakeServer, Reply};
use cloud_common::*;

#[test]
fn permanent_rejections_release_reservations_and_never_retry() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for (status, code, expected) in [
        (400, 3010, "太长"),
        (400, 3050, "音色"),
        (200, 3011, "文本"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = rt.block_on(FakeServer::start(vec![
            Reply::json(
                status,
                &format!(r#"{{"code":{code},"message":"私密正文 test-token"}}"#),
            ),
            success_reply(),
        ]));
        let (p, r, events, id, _) = replay(dir.path(), &server);
        events.wait("永久拒绝", |es| {
            es.iter().any(|e| {
                matches!(e,
            CoreEvent::SegmentRenderFailed { segment_id, message, will_retry: false, .. }
            if *segment_id == id && message.contains(expected))
            })
        });
        let metrics = r.cloud_metrics().unwrap();
        assert_eq!(
            (
                metrics.logical_calls,
                metrics.http_requests,
                metrics.retries
            ),
            (1, 1, 0)
        );
        assert_eq!(
            (metrics.reserved_micro_yuan, metrics.unknown_requests),
            (0, 0)
        );
        assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, 0);
        assert_eq!(p.segment(id).unwrap().status, aw_ffi::SegmentStatus::Failed);
        assert_eq!(server.requests().len(), 1);
        futures::executor::block_on(r.shutdown());
        let log = format!("{:?}", events.list.lock().unwrap());
        assert!(!log.contains("私密正文") && !log.contains("test-token"));
    }
}

#[test]
fn auth_and_excessive_retry_after_pause_with_no_pending_charge() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for response in [
        Reply::json(403, "私密正文 test-token"),
        Reply::json(429, "{}").header("Retry-After", "181"),
        Reply::json(503, "{}").header("Retry-After", "181"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = rt.block_on(FakeServer::start(vec![response, success_reply()]));
        let (p, r, events, id, _) = replay(dir.path(), &server);
        events.wait("云端暂停", |es| {
            es.iter()
                .any(|e| matches!(e, CoreEvent::CloudPaused { .. }))
        });
        let m = r.cloud_metrics().unwrap();
        assert_eq!((m.http_requests, m.retries, m.concurrency), (1, 0, 0));
        assert_eq!((m.reserved_micro_yuan, m.unknown_micro_yuan), (0, 0));
        assert_eq!(
            p.segment(id).unwrap().status,
            aw_ffi::SegmentStatus::Pending
        );
        assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, 0);
        futures::executor::block_on(r.shutdown());
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn lost_response_is_unsettled_even_after_resume_and_requeue() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let server = rt.block_on(FakeServer::start(vec![
        Reply::disconnect(),
        success_reply(),
    ]));
    let (p, r, events, id, chars) = replay(dir.path(), &server);
    events.wait("计费未决", |es| es.iter().any(|e| matches!(e,
        CoreEvent::SegmentRenderFailed { message, will_retry: false, .. } if message.contains("计费结果不明"))));
    assert_eq!(p.segment(id).unwrap().status, aw_ffi::SegmentStatus::Failed);
    r.resume();
    r.enqueue_book().unwrap();
    events.wait("重新排章仍然拦下同键", |es| {
        es.iter()
            .filter(|e| {
                matches!(e,
        CoreEvent::SegmentRenderFailed { segment_id, will_retry: false, .. } if *segment_id == id)
            })
            .count()
            == 2
    });
    let m = r.cloud_metrics().unwrap();
    assert_eq!((m.http_requests, m.retries, m.unknown_requests), (1, 0, 1));
    assert_eq!((m.reserved_micro_yuan, m.unknown_micro_yuan), (0, chars));
    assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, 0);
    futures::executor::block_on(r.shutdown());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn mixed_backoff_through_ffi_charges_once_and_honors_server_wait() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let server = rt.block_on(FakeServer::start(vec![
        Reply::json(503, "{}").header("Retry-After", "3"),
        Reply::json(429, "{}"),
        success_reply().delayed(Duration::from_millis(30)),
    ]));
    let (p, r, events, id, chars) = replay(dir.path(), &server);
    events.wait("混合退避后完成", |es| {
        es.iter().any(|e| {
            matches!(e,
        CoreEvent::SegmentReady { segment_id, .. } if *segment_id == id)
        })
    });
    let m = r.cloud_metrics().unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].received - requests[0].received >= Duration::from_secs(3));
    assert!(requests[2].received - requests[1].received >= Duration::from_secs(4));
    assert_eq!((m.logical_calls, m.http_requests, m.retries), (1, 3, 2));
    assert!(
        m.http_ms >= 30 && m.attempt_ms >= 30 && m.retry_wait_ms >= 7000,
        "{m:?}"
    );
    assert_eq!((m.request_chars, m.concurrency), (3 * chars, 1));
    assert_eq!((m.reserved_micro_yuan, m.unknown_requests), (0, 0));
    assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, chars);
    futures::executor::block_on(r.shutdown());
}

#[test]
/// 用户取消已经发出的请求：直接放弃，不留待核账、不拦截同键；费用按已发出计入花费。
fn cancellation_after_dispatch_is_abandoned_without_reconciliation() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let server = rt.block_on(FakeServer::start(vec![
        success_reply().delayed(Duration::from_secs(5)),
        success_reply(),
    ]));
    let (p, r, events, id, chars) = replay(dir.path(), &server);
    let start = Instant::now();
    while server.requests().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(r.cloud_metrics().unwrap().reserved_micro_yuan, chars);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    let db = rusqlite::Connection::open(dir.path().join("书.awproj/project.sqlite")).unwrap();
    let active: String = db
        .query_row(
            "SELECT id FROM cloud_charge WHERE state='active'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(p.resolve_cloud_charge(active, false).is_err());
    r.cancel_all();
    let m = r.cloud_metrics().unwrap();
    assert_eq!(
        (
            m.reserved_micro_yuan,
            m.unknown_requests,
            m.unknown_micro_yuan
        ),
        (0, 0, 0)
    );
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, chars);
    // 放弃的那次已按已发出计入花费：上限只够一句时不会再发，先暂停
    r.enqueue_preview(vec![id]);
    events.wait("按已发出计入后到了上限", |es| {
        es.iter()
            .any(|e| matches!(e, CoreEvent::CloudSpendLimitReached { .. }))
    });
    assert_eq!(server.requests().len(), 1);
    // 提高上限后同一句照常重新合成，没有被“结果不明”拦截
    p.set_cloud_spend_limit(Some(chars * 3)).unwrap();
    r.resume();
    events.wait("取消后同一句可以重新合成", |es| {
        es.iter().any(|e| {
            matches!(e,
        CoreEvent::SegmentReady { segment_id, .. } if *segment_id == id)
        })
    });
    futures::executor::block_on(r.shutdown());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn llm_usage_survives_ffi_trait_forwarding() {
    let server = FakeServer::start(vec![
        Reply::json(400, "reasoning_effort"),
        Reply::json(429, "{}").header("Retry-After", "0"),
        Reply::json(200, r#"{"choices":[{"message":{"content":"{}"}}],"usage":{"prompt_tokens":7,"completion_tokens":2,"total_tokens":9}}"#),
    ]).await;
    let engine = aw_ffi::openai_compatible_engine(
        aw_ffi::OpenAiCompatConfig {
            base_url: server.base_url.clone(),
            model: "offline".into(),
            api_key_name: None,
            timeout_ms: 3000,
            reasoning_effort: Some("low".into()),
            disable_thinking: false,
            parallel: 1,
        },
        secrets(),
    )
    .unwrap();
    let req = aw_ffi::LlmJsonRequest {
        system: "系统".into(),
        user: "正文".into(),
        schema_name: "offline".into(),
        schema_json: "{}".into(),
        max_tokens: 32,
        temperature: 0.0,
        seed: None,
        quick: false,
    };
    let (result, m) = aw_cloud::measure_llm(engine.complete_json(req)).await;
    result.unwrap();
    assert_eq!(server.requests().len(), 3);
    assert_eq!(
        (
            m.logical_calls,
            m.http_requests,
            m.retries,
            m.effort_downgrades
        ),
        (1, 3, 1, 1)
    );
    assert_eq!(
        (
            m.prompt_tokens,
            m.completion_tokens,
            m.total_tokens,
            m.usage_missing
        ),
        (Some(7), Some(2), Some(9), 2)
    );
}

/// 使用正式的 2、4、8 秒退避。两次服务忙和两次限流共享预算，界面只报两次限流。
#[test]
fn alternating_rejections_exhaust_one_budget_through_public_ffi() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let server = rt.block_on(FakeServer::start(vec![
        Reply::json(503, "{}"),
        Reply::json(429, "{}"),
        Reply::json(500, "{}"),
        Reply::json(429, "{}"),
        success_reply(),
    ]));
    let (p, r, events, id, _) = replay(dir.path(), &server);
    events.wait("四次请求后云端暂停", |es| {
        es.iter().any(|e| {
            matches!(
                e,
                CoreEvent::CloudPaused {
                    limited_requests: 2,
                    ..
                }
            )
        })
    });
    let m = r.cloud_metrics().unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!((m.http_requests, m.logical_calls, m.retries), (4, 1, 3));
    assert_eq!(
        (m.reserved_micro_yuan, m.unknown_requests, m.concurrency),
        (0, 0, 0)
    );
    assert!(m.retry_wait_ms >= 14_000);
    for (pair, seconds) in requests.windows(2).zip([2, 4, 8]) {
        assert!(pair[1].received - pair[0].received >= Duration::from_secs(seconds));
    }
    assert_eq!(
        p.segment(id).unwrap().status,
        aw_ffi::SegmentStatus::Pending
    );
    assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, 0);
    futures::executor::block_on(r.shutdown());
}

#[test]
fn reopened_book_blocks_same_key_until_explicit_bill_check() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for charged in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let server = rt.block_on(FakeServer::start(vec![
            Reply::disconnect(),
            success_reply(),
        ]));
        let (p, r, events, id, chars) = replay(dir.path(), &server);
        events.wait("断线", |es| {
            es.iter()
                .any(|e| matches!(e, CoreEvent::SegmentRenderFailed { .. }))
        });
        futures::executor::block_on(r.shutdown());
        drop((p, r));
        let p = Project::open(dir.path().join("书.awproj").to_string_lossy().into_owned()).unwrap();
        p.reset_cloud_spent().unwrap();
        let (r, events) = restart(&p, &server);
        let rows = p.pending_cloud_charges().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(server.bodies()[0]["request"]["reqid"], rows[0].id);
        assert_eq!(
            (rows[0].chars, rows[0].micro_yuan, rows[0].charged),
            (chars, chars, false)
        );
        assert_eq!(r.cloud_metrics().unwrap().unknown_micro_yuan, chars);
        r.enqueue_book().unwrap();
        events.wait("重启后拦截", |es| es.iter().any(|e| matches!(e,
            CoreEvent::SegmentRenderFailed { segment_id, message, .. } if *segment_id == id && message.contains("计费结果不明"))));
        assert_eq!(r.cloud_metrics().unwrap().http_requests, 0);
        assert_eq!(server.requests().len(), 1);
        p.resolve_cloud_charge(rows[0].id.clone(), charged).unwrap();
        assert!(p.resolve_cloud_charge(rows[0].id.clone(), true).is_err());
        assert!(p.pending_cloud_charges().unwrap().is_empty());
        assert_eq!(r.cloud_metrics().unwrap().unknown_requests, 0);
        assert_eq!(
            p.cloud_spend().unwrap().spent_micro_yuan,
            if charged { chars } else { 0 }
        );
        r.enqueue_book().unwrap();
        if charged {
            events.wait("已扣款占满上限", |es| {
                es.iter()
                    .any(|e| matches!(e, CoreEvent::CloudSpendLimitReached { .. }))
            });
            assert_eq!(server.requests().len(), 1);
        } else {
            events.wait("核对后重新排章", |es| {
                es.iter().any(
                    |e| matches!(e, CoreEvent::SegmentReady {segment_id, ..} if *segment_id == id),
                )
            });
            assert_eq!(server.requests().len(), 2);
        }
        futures::executor::block_on(r.shutdown());
        assert_eq!(p.cloud_spend().unwrap().spent_micro_yuan, chars);
        assert!(p.pending_cloud_charges().unwrap().is_empty());
    }
}

/// 子进程在假服务收到 HTTP 后直接退出，跳过 shutdown、析构和取消回调。
#[test]
fn process_exit_during_http_preserves_the_charge_and_blocks_replay() {
    const CHILD: &str = "AW_TEST_BILLING_CRASH_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(FakeServer::start(vec![
            success_reply().delayed(Duration::from_secs(10)),
        ]));
        let _live = replay(std::path::Path::new(&dir), &server);
        let start = Instant::now();
        while server.requests().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::process::exit(47);
    }
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_exit_during_http_preserves_the_charge_and_blocks_replay",
        ])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(47));
    let p = Project::open(dir.path().join("书.awproj").to_string_lossy().into_owned()).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![success_reply()]));
    let (r, events) = restart(&p, &server);
    let charges = p.pending_cloud_charges().unwrap();
    assert_eq!(charges.len(), 1);
    assert_eq!(
        charges[0].micro_yuan,
        p.cloud_spend().unwrap().limit_micro_yuan.unwrap()
    );
    assert_eq!(r.cloud_metrics().unwrap().reserved_micro_yuan, 0);
    r.enqueue_preview(vec![id]);
    events.wait("接管中断请求", |es| es.iter().any(|e| matches!(e,
        CoreEvent::SegmentRenderFailed {segment_id, message, ..} if *segment_id == id && message.contains("计费结果不明"))));
    // 未决费用也占用其他键的预算。
    r.regenerate(id).unwrap();
    events.wait("其他键不能透支", |es| {
        es.iter()
            .any(|e| matches!(e, CoreEvent::CloudSpendLimitReached { .. }))
    });
    assert!(server.requests().is_empty());
    p.resolve_cloud_charge(charges[0].id.clone(), false)
        .unwrap();
    r.resume();
    events.wait("核账后恢复", |es| {
        es.iter()
            .any(|e| matches!(e, CoreEvent::SegmentReady {segment_id, ..} if *segment_id == id))
    });
    futures::executor::block_on(r.shutdown());
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        p.cloud_spend().unwrap().spent_micro_yuan,
        charges[0].micro_yuan
    );
}
