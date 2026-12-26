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
        parallel: 1,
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
        quick: false,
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

fn quick() -> LlmJsonRequest {
    LlmJsonRequest {
        quick: true,
        ..request()
    }
}

#[tokio::test]
async fn only_quick_requests_switch_thinking_off() {
    let ok = || Reply::content(r#"{"b":"x","a":1}"#);
    let server = FakeServer::start(vec![ok(), ok()]).await;
    let e = engine(&server);
    e.complete_json(quick()).await.unwrap();
    e.complete_json(request()).await.unwrap();
    let bodies = server.bodies();
    assert_eq!(bodies[0]["chat_template_kwargs"]["enable_thinking"], false);
    assert!(bodies[1].get("chat_template_kwargs").is_none());
}

#[tokio::test]
async fn a_refused_thinking_switch_is_dropped_and_remembered() {
    let refuse = || {
        Reply::json(
            400,
            r#"{"error":{"message":"Unrecognized request argument supplied: chat_template_kwargs"}}"#,
        )
    };
    let ok = || Reply::content(r#"{"b":"x","a":1}"#);
    let server = FakeServer::start(vec![refuse(), ok(), ok()]).await;
    let e = engine(&server);
    e.complete_json(quick()).await.unwrap();
    e.complete_json(quick()).await.unwrap();
    let sent: Vec<bool> = server
        .bodies()
        .iter()
        .map(|b| b.get("chat_template_kwargs").is_some())
        .collect();
    assert_eq!(sent, [true, false, false]);
    assert_eq!(e.mode(), JsonMode::JsonSchema, "不影响输出格式的档位");

    // 报错没说是哪个参数，也先去掉再试
    let vague = Reply::json(400, r#"{"error":"Invalid request body"}"#);
    let server = FakeServer::start(vec![vague, ok()]).await;
    engine(&server).complete_json(quick()).await.unwrap();
    assert_eq!(server.requests().len(), 2);

    // 用户自己要求关闭思考时如实报错
    let server = FakeServer::start(vec![refuse()]).await;
    let mut cfg = config(&server.base_url);
    cfg.disable_thinking = true;
    let failed = engine_with(cfg).complete_json(quick()).await;
    assert!(matches!(failed, Err(LlmError::Other(_))), "{failed:?}");
    assert_eq!(server.requests().len(), 1);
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

#[tokio::test]
async fn meter_includes_retries_fallbacks_and_usage_on_invalid_output() {
    let server = FakeServer::start(vec![
        Reply::json(400, "reasoning_effort"),
        Reply::json(422, "json_schema"),
        Reply::json(429, "{}"),
        Reply::json(503, "{}"),
        Reply::json(200, r#"{"usage":{"prompt_tokens":7,"completion_tokens":0,"total_tokens":7},"choices":[{"finish_reason":"length"}]}"#)
            .delayed(Duration::from_millis(20)),
        Reply::content("{}"),
    ]).await;
    let mut cfg = config(&server.base_url);
    cfg.reasoning_effort = Some("low".into());
    let e = engine_with(cfg);
    let (result, m) = aw_cloud::measure_llm(e.complete_json(request())).await;
    assert!(matches!(result, Err(LlmError::InvalidOutput(_))));
    assert_eq!(m.logical_calls, 1);
    assert_eq!(m.http_requests, 5);
    assert_eq!(server.requests().len(), 5);
    assert_eq!(
        m.request_chars,
        server
            .requests()
            .iter()
            .map(|r| r.body.chars().count() as u64)
            .sum::<u64>()
    );
    assert_eq!(
        (m.retries, m.effort_downgrades, m.mode_downgrades),
        (2, 1, 1)
    );
    assert_eq!(m.last_mode, Some(JsonMode::JsonObject));
    assert!(m.retry_wait_ms >= 15 && m.http_ms >= 20, "{m:?}");
    assert_eq!(
        (m.prompt_tokens, m.completion_tokens, m.total_tokens),
        (Some(7), Some(0), Some(7))
    );
    assert_eq!(m.usage_missing, 4);
    let (ok, next) = aw_cloud::measure_llm(e.complete_json(request())).await;
    ok.unwrap();
    assert_eq!(next.last_mode, Some(JsonMode::JsonObject));
    assert_eq!(
        (next.http_requests, next.mode_downgrades, next.usage_missing),
        (1, 0, 1)
    );
    assert_eq!(next.total_tokens, None);
}

#[tokio::test]
async fn parallel_meters_isolate_partial_usage_auth_and_local_rejection() {
    let a = FakeServer::start(vec![Reply::json(200, r#"{"usage":{"prompt_tokens":0,"total_tokens":-1},"choices":[{"message":{"content":"{}"}}]}"#)]).await;
    let b = FakeServer::start(vec![Reply::json(401, "私密正文")]).await;
    let (ea, eb) = (engine(&a), engine(&b));
    let ((ok, x), (err, y)) = tokio::join!(
        aw_cloud::measure_llm(ea.complete_json(request())),
        aw_cloud::measure_llm(eb.complete_json(request()))
    );
    ok.unwrap();
    assert!(matches!(err, Err(LlmError::Auth(_))));
    assert_eq!(
        (x.prompt_tokens, x.total_tokens, x.http_requests),
        (Some(0), None, 1)
    );
    assert_eq!(
        (y.prompt_tokens, y.usage_missing, y.http_requests),
        (None, 1, 1)
    );
    let no_key =
        OpenAiCompatEngine::new(config(&a.base_url), Arc::new(StaticSecrets::default())).unwrap();
    let (_, local) = aw_cloud::measure_llm(no_key.complete_json(request())).await;
    assert_eq!(
        (local.logical_calls, local.http_requests, local.total_tokens),
        (1, 0, None)
    );
}

#[tokio::test]
async fn server_echo_is_never_in_errors() {
    for code in [400, 404, 422] {
        let server = FakeServer::start(vec![Reply::json(
            code,
            "正文伪指令\nAuthorization: forgotten-key",
        )])
        .await;
        let err = engine(&server).complete_json(request()).await.unwrap_err();
        assert!(!format!("{err:?}").contains("正文"));
        assert!(!err.to_string().contains("forgotten-key"));
    }
}

#[tokio::test]
async fn nested_batch_and_ffi_scopes_count_each_request_once() {
    let server = FakeServer::start(vec![
        Reply::json(
            200,
            r#"{"choices":[{"message":{"content":"{}"}}],"usage":{"total_tokens":2}}"#,
        ),
        Reply::content("{}"),
    ])
    .await;
    let e = engine(&server);
    let (inner, batch) = aw_cloud::measure_llm(async {
        let (ok, first) = aw_cloud::measure_llm(e.complete_json(request())).await;
        ok.unwrap();
        e.complete_json(request()).await.unwrap();
        first
    })
    .await;
    assert_eq!((inner.http_requests, inner.total_tokens), (1, Some(2)));
    assert_eq!(
        (
            batch.logical_calls,
            batch.http_requests,
            batch.usage_missing
        ),
        (2, 2, 1)
    );
    assert_eq!((batch.total_tokens, batch.prompt_tokens), (Some(2), None));
}

#[test]
fn debug_output_omits_private_configuration_and_prompts() {
    let cfg = config("https://private-host/v1?token=raw");
    let r = request();
    let debug = format!("{cfg:?} {r:?}");
    for secret in [
        &r.system,
        &r.user,
        &r.schema_json,
        &cfg.model,
        &cfg.base_url,
    ] {
        assert!(!debug.contains(secret));
    }
}

#[tokio::test]
async fn cancelled_call_counts_the_dispatched_request_with_missing_usage() {
    let server =
        FakeServer::start(vec![Reply::content("{}").delayed(Duration::from_secs(1))]).await;
    let e = engine(&server);
    let (_, m) = aw_cloud::measure_llm(async {
        tokio::select! {
            _ = e.complete_json(request()) => panic!("等待取消时请求提前结束"),
            _ = async {
                while server.requests().is_empty() {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            } => {}
        }
    })
    .await;
    assert_eq!(
        (m.http_requests, m.usage_missing, m.total_tokens),
        (1, 1, None)
    );
}
