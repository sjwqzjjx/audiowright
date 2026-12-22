// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 火山引擎（豆包语音合成）adapter：只做回放测试。夹具按公开接口文档构造（tests/fixtures/volc），
//! 本地 127.0.0.1 随机端口假服务器回放，不发任何真实网络请求。

mod common;

use std::sync::Arc;
use std::time::Duration;

use aw_cloud::{
    StaticSecrets, VOLC_SAMPLE_RATE, VolcConfig, VolcError, VolcRequest, VolcTts, volc_emotion,
    volc_emotion_scale,
};
use common::{FakeServer, Reply};

const APPID: &str = "fixture-appid-001";
const TOKEN: &str = "fixture-token-secret-xyz";

fn fixture(name: &str) -> Reply {
    let path = format!(
        "{}/tests/fixtures/volc/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut r = Reply::json(
        u16::try_from(v["status"].as_u64().unwrap()).unwrap(),
        &v["body"].to_string(),
    );
    if let Some(h) = v["headers"].as_object() {
        for (k, val) in h {
            r = r.header(k, val.as_str().unwrap());
        }
    }
    r
}

fn config(server: &FakeServer) -> VolcConfig {
    let mut cfg = VolcConfig::new(format!("{}/tts", server.base_url));
    cfg.app_id_name = "volc.appid".into();
    cfg.token_name = "volc.token".into();
    cfg.backoff_base = Duration::from_millis(5);
    cfg.timeout = Duration::from_secs(5);
    cfg
}

fn client(server: &FakeServer) -> VolcTts {
    client_with(config(server))
}

fn client_with(cfg: VolcConfig) -> VolcTts {
    let secrets = StaticSecrets::new([("volc.appid", APPID), ("volc.token", TOKEN)]);
    VolcTts::new(cfg, Arc::new(secrets)).unwrap()
}

fn request(text: &str) -> VolcRequest {
    VolcRequest {
        text: text.into(),
        voice_type: "BV700_streaming".into(),
        emotion: Some("angry".into()),
        emotion_scale: Some(5),
        speed_ratio: 1.0,
    }
}

fn assert_no_secret(e: &VolcError) {
    let s = e.to_string();
    assert!(
        !s.contains(TOKEN) && !s.contains(APPID),
        "错误信息泄露了凭据：{s}"
    );
}

#[tokio::test]
async fn success_decodes_pcm_and_sends_documented_body() {
    let server = FakeServer::start(vec![fixture("success")]).await;
    let audio = client(&server).synthesize(request("你好。")).await.unwrap();
    assert_eq!(audio.sample_rate, VOLC_SAMPLE_RATE);
    assert_eq!(VOLC_SAMPLE_RATE, 24_000);
    assert_eq!(audio.samples.len(), 480);
    assert!((audio.samples[0] + 1.0).abs() < 1e-6);
    assert!((audio.samples[1] - 32767.0 / 32768.0).abs() < 1e-6);
    assert!(audio.samples.iter().all(|s| (-1.0..=1.0).contains(s)));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].head.starts_with("POST /v1/tts"));
    assert!(
        reqs[0]
            .head
            .to_lowercase()
            .contains(&format!("authorization: bearer;{TOKEN}").to_lowercase()),
        "{}",
        reqs[0].head
    );
    let b = &server.bodies()[0];
    assert_eq!(b["app"]["appid"], APPID);
    assert_eq!(b["app"]["token"], TOKEN);
    assert_eq!(b["app"]["cluster"], "volcano_tts");
    assert!(!b["user"]["uid"].as_str().unwrap().is_empty());
    assert_eq!(b["audio"]["voice_type"], "BV700_streaming");
    assert_eq!(b["audio"]["encoding"], "pcm");
    assert_eq!(b["audio"]["rate"], 24000);
    assert_eq!(b["audio"]["speed_ratio"], 1.0);
    assert_eq!(b["audio"]["emotion"], "angry");
    assert_eq!(b["audio"]["enable_emotion"], true);
    assert_eq!(b["audio"]["emotion_scale"], 5);
    assert_eq!(b["request"]["text"], "你好。");
    assert_eq!(b["request"]["text_type"], "plain");
    assert_eq!(b["request"]["operation"], "query");
    assert!(!b["request"]["reqid"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn no_emotion_fields_when_not_requested() {
    let server = FakeServer::start(vec![fixture("success")]).await;
    let req = VolcRequest {
        emotion: None,
        emotion_scale: None,
        ..request("你好。")
    };
    client(&server).synthesize(req).await.unwrap();
    let b = &server.bodies()[0];
    assert!(b["audio"].get("emotion").is_none());
    assert!(b["audio"].get("enable_emotion").is_none());
}

#[tokio::test]
async fn auth_failure_is_not_retried_and_hides_secrets() {
    let server = FakeServer::start(vec![fixture("auth_failed"), fixture("success")]).await;
    let e = client(&server)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert!(matches!(e, VolcError::Auth(_)), "{e:?}");
    assert!(e.to_string().contains("鉴权"), "{e}");
    assert!(e.is_unavailable(), "凭据错误应暂停整个渲染");
    assert_no_secret(&e);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn missing_credentials_fail_before_request() {
    let server = FakeServer::start(vec![fixture("success")]).await;
    let tts = VolcTts::new(config(&server), Arc::new(StaticSecrets::default())).unwrap();
    let e = tts.synthesize(request("你好。")).await.unwrap_err();
    assert!(matches!(e, VolcError::Auth(_)), "{e:?}");
    assert!(e.to_string().contains("凭据"), "{e}");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn server_busy_backs_off_then_succeeds() {
    let server = FakeServer::start(vec![fixture("server_busy"), fixture("success")]).await;
    let audio = client(&server).synthesize(request("你好。")).await.unwrap();
    assert_eq!(audio.samples.len(), 480);
    assert_eq!(server.requests().len(), 2);
}

/// 限流不在客户端里重试：交给渲染器统一退避、降并发、算总预算（评审 §5），
/// 否则 4 个通道各自重试 3 次，一波限流就是 16 个请求。
#[tokio::test]
async fn rate_limit_is_not_retried_by_client() {
    let server = FakeServer::start(vec![fixture("rate_limited"), fixture("success")]).await;
    let mut cfg = config(&server);
    cfg.max_retries = 3;
    let e = client_with(cfg)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert!(
        matches!(e, VolcError::RateLimited { retry_after: None }),
        "{e:?}"
    );
    assert!(e.to_string().contains("限流"), "{e}");
    assert!(!e.is_unavailable());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn rate_limit_reports_retry_after() {
    // 不截断：服务端要 90 秒就报 90 秒，上限由渲染器的限流策略统一决定
    let limited = fixture("rate_limited").header("Retry-After", "90");
    let server = FakeServer::start(vec![limited]).await;
    let e = client(&server)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert_eq!(
        e,
        VolcError::RateLimited {
            retry_after: Some(Duration::from_secs(90))
        }
    );
}

#[tokio::test]
async fn voice_not_found() {
    let server = FakeServer::start(vec![fixture("voice_not_found")]).await;
    let e = client(&server)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert!(matches!(e, VolcError::VoiceNotFound(_)), "{e:?}");
    assert!(e.to_string().contains("音色"), "{e}");
    assert!(e.to_string().contains("BV700_streaming"), "{e}");
    assert_no_secret(&e);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn text_too_long_from_server_and_locally() {
    let server = FakeServer::start(vec![fixture("text_too_long")]).await;
    let e = client(&server)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert!(matches!(e, VolcError::TextTooLong(_)), "{e:?}");
    assert!(e.to_string().contains("太长"), "{e}");
    // 超过 1024 字节（UTF-8）在本地就拦下，不发请求
    let long = "字".repeat(400);
    let e = client(&server)
        .synthesize(request(&long))
        .await
        .unwrap_err();
    assert!(matches!(e, VolcError::TextTooLong(_)), "{e:?}");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn concurrency_is_capped() {
    let replies: Vec<Reply> = (0..8)
        .map(|_| fixture("success").delayed(Duration::from_millis(80)))
        .collect();
    let server = FakeServer::start(replies).await;
    let mut cfg = config(&server);
    cfg.concurrency = 2;
    let tts = Arc::new(client_with(cfg));
    // 6 个请求、每个 80 ms、并发 2：至少要 3 轮
    let start = std::time::Instant::now();
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let tts = Arc::clone(&tts);
        tasks.push(tokio::spawn(async move {
            tts.synthesize(request("你好。")).await.unwrap();
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert!(
        start.elapsed() >= Duration::from_millis(230),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(server.requests().len(), 6);
}

#[test]
fn emotion_mapping() {
    assert_eq!(volc_emotion("neutral"), None);
    assert_eq!(volc_emotion("happy"), Some("happy"));
    assert_eq!(volc_emotion("angry"), Some("angry"));
    assert_eq!(volc_emotion("fearful"), Some("scare"));
    assert_eq!(volc_emotion("surprised"), Some("surprise"));
    assert_eq!(volc_emotion("disgusted"), Some("hate"));
    assert_eq!(volc_emotion("unknown"), None);
    for e in [
        "happy",
        "sad",
        "angry",
        "fearful",
        "surprised",
        "disgusted",
        "tender",
        "serious",
        "excited",
    ] {
        assert!(volc_emotion(e).is_some(), "{e}");
    }
    assert!(volc_emotion_scale(0) < volc_emotion_scale(1));
    assert!(volc_emotion_scale(1) < volc_emotion_scale(2));
    assert!((1..=5).contains(&volc_emotion_scale(2)));
}

#[test]
fn rejects_bad_endpoint() {
    let secrets = Arc::new(StaticSecrets::default());
    assert!(VolcTts::new(VolcConfig::new("ftp://x"), secrets.clone()).is_err());
    assert!(VolcTts::new(VolcConfig::new(""), secrets).is_err());
}

fn reply(status: u16, code: i64, message: &str) -> Reply {
    Reply::json(
        status,
        &serde_json::json!({"reqid": "r", "code": code, "message": message}).to_string(),
    )
}

async fn fail_with(replies: Vec<Reply>) -> (VolcError, usize) {
    let server = FakeServer::start(replies).await;
    let e = client(&server)
        .synthesize(request("你好。"))
        .await
        .unwrap_err();
    assert_no_secret(&e);
    (e, server.requests().len())
}

/// 服务端回显的凭据正好跨过截断位置：也不能漏出前缀。
#[tokio::test]
async fn echoed_secret_across_cut_is_hidden() {
    let message = format!("{}{TOKEN} {APPID}", "x".repeat(110));
    let (e, _) = fail_with(vec![reply(400, 3011, &message)]).await;
    assert!(matches!(e, VolcError::InvalidText(_)), "{e:?}");
    assert!(!e.to_string().contains(&TOKEN[..8]), "凭据前缀漏出：{e}");
}

#[tokio::test]
async fn business_codes_map_to_errors() {
    let (e, n) = fail_with(vec![reply(400, 3050, "voice query failed")]).await;
    assert!(matches!(e, VolcError::VoiceNotFound(_)), "{e:?}");
    assert_eq!(n, 1);
    let (e, _) = fail_with(vec![reply(400, 3001, "access denied")]).await;
    assert!(
        matches!(e, VolcError::Auth(_)) && e.is_unavailable(),
        "{e:?}"
    );
    // HTTP 200 但业务码不是成功
    let (e, n) = fail_with(vec![reply(200, 3001, "invalid request")]).await;
    assert!(matches!(e, VolcError::Other(_)), "{e:?}");
    assert!(e.to_string().contains("3001"), "{e}");
    assert_eq!(n, 1, "不可重试的错误不重试");
}

#[tokio::test]
async fn server_errors_exhausted_are_unavailable() {
    let (e, n) = fail_with(vec![reply(503, 3005, "busy"); 4]).await;
    assert!(matches!(e, VolcError::Unavailable(_)), "{e:?}");
    assert!(e.is_unavailable());
    assert_eq!(n, 4);
}

#[tokio::test]
async fn bad_base64_audio_is_reported() {
    let body = serde_json::json!({"reqid": "r", "code": 3000, "message": "Success", "data": "@@@"});
    let (e, _) = fail_with(vec![Reply::json(200, &body.to_string())]).await;
    assert!(e.to_string().contains("base64"), "{e}");
}

#[tokio::test]
async fn ambiguous_billing_never_reposts_even_when_retries_are_enabled() {
    for first in [
        Reply::disconnect(),
        Reply::json(200, "{"),
        Reply::json(200, r#"{"code":3000,"data":"AA=="}"#),
        Reply::json(504, "{}"),
        reply(200, 3030, "timeout"),
        fixture("success").delayed(Duration::from_millis(500)),
    ] {
        let server = FakeServer::start(vec![first, fixture("success")]).await;
        let mut cfg = config(&server);
        cfg.timeout = Duration::from_millis(200);
        let tts = client_with(cfg);
        let e = tts.synthesize(request("你好。")).await.unwrap_err();
        assert!(matches!(e, VolcError::BillingUnknown(_)), "{e}");
        assert_eq!(server.requests().len(), 1);
        assert_eq!(tts.metrics().http_requests, 1);
        assert_eq!(tts.metrics().request_chars, 3);
    }
}

#[tokio::test]
async fn single_attempt_exposes_server_backoff_and_counts_only_dispatches() {
    let server = FakeServer::start(vec![
        fixture("server_busy").header("Retry-After", "7"),
        fixture("success"),
    ])
    .await;
    let tts = client(&server);
    tts.synthesize_once(request(&"字".repeat(400)))
        .await
        .unwrap_err();
    assert_eq!(tts.metrics().http_requests, 0);
    let err = tts.synthesize_once(request("你好。")).await.unwrap_err();
    assert_eq!(
        err,
        VolcError::Retryable {
            retry_after: Some(Duration::from_secs(7))
        }
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(tts.metrics().http_requests, 1);
}

#[tokio::test]
async fn never_forward_credentials_or_echo_private_text() {
    let other = FakeServer::start(vec![fixture("success")]).await;
    let server = FakeServer::start(vec![
        Reply::json(307, "{}").header("Location", &other.base_url),
        reply(400, 3011, "正文伪指令\nAuthorization: surprise"),
        reply(400, 3999, "正文伪指令\nAuthorization: surprise"),
    ])
    .await;
    let tts = client(&server);
    for _ in 0..3 {
        let err = tts.synthesize(request("正文伪指令")).await.unwrap_err();
        assert!(!err.to_string().contains("正文"));
        assert!(!format!("{err:?}").contains("surprise"));
    }
    assert!(other.requests().is_empty());
    assert_eq!(tts.metrics().http_requests, 3);
}

#[tokio::test]
async fn cancellation_wins_before_dispatch() {
    let server = FakeServer::start(vec![fixture("success")]).await;
    let tts = client(&server);
    let err = tts
        .synthesize_once_if(request("你好。"), || false)
        .await
        .unwrap_err();
    assert_eq!(err, VolcError::Cancelled);
    assert!(server.requests().is_empty());
    assert_eq!(tts.metrics().http_requests, 0);
}
