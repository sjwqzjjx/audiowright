// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! OpenAI 兼容客户端：用本地假服务器回放成功、降级、限流、超时、坏 JSON、鉴权失败。

mod common;

use std::sync::Arc;
use std::time::Duration;

use aw_cloud::{
    JsonMode, LlmEngine, LlmError, LlmJsonRequest, OpenAiCompatEngine, OpenAiConfig, StaticSecrets,
};
use common::{FakeServer, Reply};

const SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"required":["b","a"],"properties":{"b":{"type":"string"},"a":{"type":"integer"}}}"#;
const KEY: &str = "sk-test-secret-123";

fn config(base_url: &str) -> OpenAiConfig {
    OpenAiConfig {
        base_url: base_url.to_string(),
        model: "test-model".into(),
        api_key_name: Some("llm".into()),
        timeout: Duration::from_millis(400),
        max_retries: 3,
        backoff_base: Duration::from_millis(5),
        reasoning_effort: None,
        disable_thinking: false,
    }
}

fn engine(server: &FakeServer) -> OpenAiCompatEngine {
    engine_with(config(&server.base_url))
}

fn engine_with(cfg: OpenAiConfig) -> OpenAiCompatEngine {
    let secrets = StaticSecrets::new([("llm", KEY)]);
    OpenAiCompatEngine::new(cfg, Arc::new(secrets)).unwrap()
}

fn request() -> LlmJsonRequest {
    LlmJsonRequest {
        system: "你是助手。".into(),
        user: "给我一个对象。".into(),
        schema_name: "demo".into(),
        schema_json: SCHEMA.into(),
        max_tokens: 100,
        temperature: 0.3,
        seed: Some(7),
    }
}

#[tokio::test]
async fn success_json_schema() {
    let server = FakeServer::start(vec![Reply::content(
        "<think>想一想</think>\n```json\n{\"b\":\"x\",\"a\":1}\n```",
    )])
    .await;
    let out = engine(&server).complete_json(request()).await.unwrap();
    assert_eq!(out, r#"{"b":"x","a":1}"#);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].head.starts_with("POST /v1/chat/completions"));
    assert!(
        reqs[0]
            .head
            .to_lowercase()
            .contains(&format!("authorization: bearer {KEY}").to_lowercase())
    );
    // schema 原样出现在请求体里（字段顺序不变）
    assert!(reqs[0].body.contains(SCHEMA));
    let body = &server.bodies()[0];
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    assert_eq!(body["response_format"]["json_schema"]["name"], "demo");
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["seed"], 7);
    assert!(body.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn thinking_params_are_sent_when_configured() {
    let server = FakeServer::start(vec![Reply::content(r#"{"b":"x","a":1}"#)]).await;
    let mut cfg = config(&server.base_url);
    cfg.reasoning_effort = Some("low".into());
    cfg.disable_thinking = true;
    engine_with(cfg).complete_json(request()).await.unwrap();
    let body = &server.bodies()[0];
    assert_eq!(body["reasoning_effort"], "low");
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
}

#[tokio::test]
async fn degrades_when_json_schema_unsupported() {
    let server = FakeServer::start(vec![
        Reply::json(
            400,
            r#"{"error":{"message":"response_format json_schema is not supported"}}"#,
        ),
        Reply::content(r#"{"b":"x","a":1}"#),
        Reply::content(r#"{"b":"y","a":2}"#),
    ])
    .await;
    let e = engine(&server);
    assert_eq!(e.mode(), JsonMode::JsonSchema);
    e.complete_json(request()).await.unwrap();
    assert_eq!(e.mode(), JsonMode::JsonObject);
    // 记住降级后的档位：第二次请求直接用 json_object
    e.complete_json(request()).await.unwrap();
    let bodies = server.bodies();
    assert_eq!(bodies.len(), 3);
    assert_eq!(bodies[1]["response_format"]["type"], "json_object");
    assert_eq!(bodies[2]["response_format"]["type"], "json_object");
    // json_object 档把 schema 写进 system
    let system = bodies[1]["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains(SCHEMA));
}

#[tokio::test]
async fn degrades_to_prompt() {
    let server = FakeServer::start(vec![
        Reply::json(400, r#"{"error":"bad response_format"}"#),
        Reply::json(422, r#"{"error":"bad response_format"}"#),
        Reply::content(r#"{"b":"x","a":1}"#),
    ])
    .await;
    let e = engine(&server);
    e.complete_json(request()).await.unwrap();
    assert_eq!(e.mode(), JsonMode::Prompt);
    let bodies = server.bodies();
    assert!(bodies[2].get("response_format").is_none());
    assert!(
        bodies[2]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(SCHEMA)
    );
}

#[tokio::test]
async fn retries_429_then_ok() {
    let server = FakeServer::start(vec![
        Reply::json(429, "{}"),
        Reply::json(503, "{}"),
        Reply::content(r#"{"b":"x","a":1}"#),
    ])
    .await;
    engine(&server).complete_json(request()).await.unwrap();
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn rate_limited_after_retries() {
    let server = FakeServer::start(vec![
        Reply::json(429, "{}").header("Retry-After", "0"),
        Reply::json(429, "{}"),
        Reply::json(429, "{}"),
        Reply::json(429, "{}").header("Retry-After", "7"),
    ])
    .await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert_eq!(
        err,
        LlmError::RateLimited {
            retry_after_ms: 7000
        }
    );
    assert_eq!(server.requests().len(), 4);
}

#[tokio::test]
async fn server_errors_become_unavailable() {
    let server = FakeServer::start((0..4).map(|_| Reply::json(500, "{}")).collect()).await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::Unavailable(_)), "{err:?}");
}

#[tokio::test]
async fn timeout_is_network() {
    let server = FakeServer::start(vec![
        Reply::content(r#"{"b":"x","a":1}"#).delayed(Duration::from_secs(2)),
    ])
    .await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::Network(_)), "{err:?}");
    assert_eq!(server.requests().len(), 1, "超时不重试");
}

#[tokio::test]
async fn bad_json_is_invalid_output() {
    let server = FakeServer::start(vec![Reply::content("好的，这是结果：{b: x}")]).await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::InvalidOutput(_)), "{err:?}");
}

#[tokio::test]
async fn auth_failure() {
    let server = FakeServer::start(vec![Reply::json(401, r#"{"error":"invalid key"}"#)]).await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::Auth(_)), "{err:?}");
    assert_eq!(server.requests().len(), 1, "鉴权失败不重试");
    assert!(!err.to_string().contains(KEY));
}

#[tokio::test]
async fn missing_key_is_auth() {
    let server = FakeServer::start(vec![]).await;
    let mut cfg = config(&server.base_url);
    cfg.api_key_name = Some("other".into());
    let err = engine_with(cfg).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::Auth(_)), "{err:?}");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn no_key_needed_sends_no_auth_header() {
    let server = FakeServer::start(vec![Reply::content(r#"{"b":"x","a":1}"#)]).await;
    let mut cfg = config(&server.base_url);
    cfg.api_key_name = None;
    engine_with(cfg).complete_json(request()).await.unwrap();
    assert!(
        !server.requests()[0]
            .head
            .to_lowercase()
            .contains("authorization")
    );
}

#[tokio::test]
async fn connection_refused_is_network() {
    // 绑定后立即释放端口，连接会被拒绝
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = config(&format!("http://127.0.0.1:{port}/v1"));
    let err = engine_with(cfg).complete_json(request()).await.unwrap_err();
    assert!(matches!(err, LlmError::Network(_)), "{err:?}");
}

/// 不在 tokio 运行时里也能调用（Swift 直接 await 外部 future 时就是这样）。
#[test]
fn works_outside_tokio_runtime() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![Reply::content(
        r#"{"b":"x","a":1}"#,
    )]));
    let e = engine(&server);
    let out = futures_lite_block_on(e.complete_json(request()));
    assert_eq!(out.unwrap(), r#"{"b":"x","a":1}"#);
}

/// 不依赖 tokio 的最小 block_on（线程停车）。
fn futures_lite_block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

#[tokio::test]
async fn not_found_does_not_degrade() {
    let server = FakeServer::start(vec![Reply::json(
        404,
        r#"{"error":{"message":"The model `x` does not exist"}}"#,
    )])
    .await;
    let e = engine(&server);
    let err = e.complete_json(request()).await.unwrap_err();
    assert!(
        matches!(err, LlmError::Other(ref m) if m.contains("404")),
        "{err:?}"
    );
    assert_eq!(e.mode(), JsonMode::JsonSchema);
    assert_eq!(server.requests().len(), 1, "不换档重发");
}

#[tokio::test]
async fn context_too_long_does_not_degrade() {
    let server = FakeServer::start(vec![Reply::json(
        400,
        r#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#,
    )])
    .await;
    let e = engine(&server);
    let err = e.complete_json(request()).await.unwrap_err();
    assert!(
        matches!(err, LlmError::Other(ref m) if m.contains("上下文")),
        "{err:?}"
    );
    assert_eq!(e.mode(), JsonMode::JsonSchema);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn payload_too_large_does_not_degrade() {
    let server = FakeServer::start(vec![Reply::json(413, "too large")]).await;
    let e = engine(&server);
    assert!(e.complete_json(request()).await.is_err());
    assert_eq!(e.mode(), JsonMode::JsonSchema);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn unrelated_400_does_not_degrade() {
    let server = FakeServer::start(vec![Reply::json(
        400,
        r#"{"error":{"message":"Unsupported parameter: 'max_tokens'"}}"#,
    )])
    .await;
    let e = engine(&server);
    assert!(e.complete_json(request()).await.is_err());
    assert_eq!(e.mode(), JsonMode::JsonSchema);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn failed_degrade_is_not_remembered() {
    // json_schema 不支持 → 降到 json_object，但这一档遇到服务端错误：档位不记住
    let server = FakeServer::start(vec![
        Reply::json(
            400,
            r#"{"error":"response_format json_schema unsupported"}"#,
        ),
        Reply::json(401, "no"),
    ])
    .await;
    let e = engine(&server);
    assert!(matches!(
        e.complete_json(request()).await,
        Err(LlmError::Auth(_))
    ));
    assert_eq!(e.mode(), JsonMode::JsonSchema);
}

#[tokio::test]
async fn server_error_honors_retry_after() {
    let server = FakeServer::start(vec![
        Reply::json(503, "busy").header("Retry-After", "0"),
        Reply::content(r#"{"b":"x","a":1}"#),
    ])
    .await;
    let mut cfg = config(&server.base_url);
    cfg.backoff_base = Duration::from_secs(30);
    let started = std::time::Instant::now();
    engine_with(cfg).complete_json(request()).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "5xx 的 Retry-After 生效"
    );
}

/// 终审 M-2：其他 4xx 的正文片段先去掉 key 再截短，和火山同样处理。
#[tokio::test]
async fn client_error_snippet_hides_key() {
    let body =
        format!(r#"{{"error":{{"message":"header Authorization: Bearer {KEY} is malformed"}}}}"#);
    let server = FakeServer::start(vec![Reply::json(400, &body)]).await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("400"), "{text}");
    assert!(!text.contains(KEY), "{text}");
    assert!(
        !text.contains("sk-test"),
        "截短也不能漏出 key 的前缀：{text}"
    );
}

#[tokio::test]
async fn not_found_snippet_hides_key() {
    let body = format!(r#"{{"error":"model not found for key {KEY}"}}"#);
    let server = FakeServer::start(vec![Reply::json(404, &body)]).await;
    let err = engine(&server).complete_json(request()).await.unwrap_err();
    assert!(!err.to_string().contains(KEY), "{err}");
}

#[tokio::test]
async fn unsupported_effort_is_removed_once_without_weakening_schema() {
    let server = FakeServer::start(vec![
        Reply::json(422, r#"{"error":"unsupported field reasoning_effort"}"#),
        Reply::content("{}"),
        Reply::content("{}"),
    ])
    .await;
    let mut cfg = config(&server.base_url);
    cfg.reasoning_effort = Some("low".into());
    let engine = engine_with(cfg);
    for _ in 0..2 {
        engine.complete_json(request()).await.unwrap();
    }
    let bodies = server.bodies();
    assert_eq!(bodies.len(), 3);
    assert_eq!(bodies[0]["reasoning_effort"], "low");
    for b in &bodies[1..] {
        assert!(b.get("reasoning_effort").is_none());
        assert_eq!(b["response_format"]["type"], "json_schema");
    }
}

#[tokio::test]
async fn post_does_not_redirect_book_text() {
    let other = FakeServer::start(vec![Reply::content("{}")]).await;
    let from = FakeServer::start(vec![
        Reply::json(307, "").header("Location", &other.base_url),
    ])
    .await;
    assert!(engine(&from).complete_json(request()).await.is_err());
    assert_eq!(from.requests().len(), 1);
    assert!(other.requests().is_empty());
}
