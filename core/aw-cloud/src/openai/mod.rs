// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! OpenAI 兼容的 chat/completions 客户端（设计 §5）：json_schema → json_object → 纯提示词的
//! 降级链；429 / 5xx / 连接失败指数退避重试；剥掉 `<think>` 段。Key 由 `SecretStore` 按名字取，
//! 只放进请求头，不进日志和错误信息。

mod body;

use crate::metrics::Meter;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use reqwest::StatusCode;

use crate::{LlmEngine, LlmError, LlmJsonRequest, SecretStore, runtime};

pub use body::{TRUNCATED_MESSAGE, extract_json};

/// 服务端建议的等待时间最多认这么久。
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq)]
pub struct OpenAiConfig {
    /// 例如 `https://api.example.com/v1`（不含 `/chat/completions`）。
    pub base_url: String,
    pub model: String,
    /// 钥匙串里的密钥名；None 表示接口不需要 key（如本机 Ollama）。
    pub api_key_name: Option<String>,
    /// 单次请求超时（默认 120 s）。超时不重试。
    pub timeout: Duration,
    /// 429 / 5xx / 连接失败的重试次数（默认 3）。
    pub max_retries: u32,
    /// 退避基数：第 n 次重试前等 `backoff_base * 2^n`（默认 1 s）。
    pub backoff_base: Duration,
    /// 支持思考档位的接口：传 `reasoning_effort`（如 "low"）。None 不传。
    pub reasoning_effort: Option<String>,
    /// 传 `chat_template_kwargs.enable_thinking = false`（Qwen 系列等）。不认这个参数的接口可能报错，默认关。
    pub disable_thinking: bool,
    /// 最多同时发几个请求（默认 1）。
    pub parallel: usize,
}

impl std::fmt::Debug for OpenAiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiConfig").finish_non_exhaustive()
    }
}

impl OpenAiConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key_name: None,
            timeout: Duration::from_secs(120),
            max_retries: 3,
            backoff_base: Duration::from_secs(1),
            reasoning_effort: None,
            disable_thinking: false,
            parallel: 1,
        }
    }
}

/// 当前使用的结构化输出方式。降级后记住，后续请求沿用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonMode {
    JsonSchema = 0,
    JsonObject = 1,
    Prompt = 2,
}

impl JsonMode {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::JsonSchema,
            1 => Self::JsonObject,
            _ => Self::Prompt,
        }
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::JsonSchema => Some(Self::JsonObject),
            Self::JsonObject => Some(Self::Prompt),
            Self::Prompt => None,
        }
    }
}

pub struct OpenAiCompatEngine(Arc<Inner>);

struct Inner {
    cfg: OpenAiConfig,
    secrets: Arc<dyn SecretStore>,
    client: reqwest::Client,
    url: String,
    mode: AtomicU8,
    omit_effort: AtomicBool,
    /// 接口不认“关闭思考”的参数，以后的快速请求不再带。
    omit_quick: AtomicBool,
}

/// 一次 HTTP 往返（含重试）的失败。
enum SendError {
    /// 400 / 422 且正文明确说不认 response_format / json_schema：换下一档重发。
    Unsupported(u16),
    UnsupportedEffort(u16),
    /// 其他 400 / 422。带着“关闭思考”的参数时先去掉它再试一次。
    Rejected(LlmError),
    Llm(LlmError),
}

impl OpenAiCompatEngine {
    pub fn new(cfg: OpenAiConfig, secrets: Arc<dyn SecretStore>) -> Result<Self, LlmError> {
        let base = cfg.base_url.trim().trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(LlmError::Other(
                "接口地址要以 http:// 或 https:// 开头".into(),
            ));
        }
        if cfg.model.trim().is_empty() {
            return Err(LlmError::Other("没有填写模型名".into()));
        }
        let client = reqwest::Client::builder()
            // 307/308 会重发包含正文的 POST。地址变更必须由用户重新确认。
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(cfg.timeout)
            .build()
            .map_err(|_| LlmError::Other("网络客户端初始化失败".into()))?;
        let url = format!("{base}/chat/completions");
        Ok(Self(Arc::new(Inner {
            cfg,
            secrets,
            client,
            url,
            omit_effort: AtomicBool::new(false),
            omit_quick: AtomicBool::new(false),
            mode: AtomicU8::new(JsonMode::JsonSchema as u8),
        })))
    }

    pub fn mode(&self) -> JsonMode {
        JsonMode::from_u8(self.0.mode.load(Ordering::Relaxed))
    }
}

#[async_trait::async_trait]
impl LlmEngine for OpenAiCompatEngine {
    async fn complete_json(&self, req: LlmJsonRequest) -> Result<String, LlmError> {
        let inner = Arc::clone(&self.0);
        let meter = Meter::current();
        meter.update(|m| m.logical_calls += 1);
        runtime::spawn(async move { inner.complete(req, meter).await })?.await?
    }

    fn parallel(&self) -> usize {
        self.0.cfg.parallel
    }
}

impl Inner {
    async fn complete(&self, mut req: LlmJsonRequest, meter: Meter) -> Result<String, LlmError> {
        let key = self.api_key()?;
        let start = JsonMode::from_u8(self.mode.load(Ordering::Relaxed));
        let mut mode = start;
        let mut cfg = self.cfg.clone();
        if self.omit_effort.load(Ordering::Relaxed) {
            cfg.reasoning_effort = None;
        }
        let asked_quick = req.quick;
        req.quick &= !self.omit_quick.load(Ordering::Relaxed);
        loop {
            let body = body::request_body(&cfg, mode, &req)?;
            meter.update(|m| m.last_mode = Some(mode));
            match self.send(&body, key.as_deref(), &meter).await {
                Ok(text) => {
                    // 降级后的档位只有成功过才记住（同一个引擎实例内有效）
                    if mode != start {
                        self.mode.store(mode as u8, Ordering::Relaxed);
                    }
                    if cfg.reasoning_effort.is_none() && self.cfg.reasoning_effort.is_some() {
                        self.omit_effort.store(true, Ordering::Relaxed);
                    }
                    if asked_quick && !req.quick {
                        self.omit_quick.store(true, Ordering::Relaxed);
                    }
                    return body::parse_response(&text);
                }
                Err(SendError::UnsupportedEffort(status)) => {
                    if cfg.reasoning_effort.take().is_none() {
                        return Err(LlmError::Other(format!(
                            "接口拒绝了推理强度参数（HTTP {status}）"
                        )));
                    }
                    meter.update(|m| m.effort_downgrades += 1);
                }
                Err(SendError::Rejected(e)) => {
                    // 用户在设置里要求关闭思考时不擅自改变
                    if !req.quick || cfg.disable_thinking {
                        return Err(e);
                    }
                    req.quick = false;
                }
                Err(SendError::Unsupported(status)) => match mode.next() {
                    Some(next) => {
                        mode = next;
                        meter.update(|m| m.mode_downgrades += 1);
                    }
                    None => {
                        return Err(LlmError::Other(format!("接口拒绝了请求（HTTP {status}）")));
                    }
                },
                Err(SendError::Llm(e)) => return Err(e),
            }
        }
    }

    fn api_key(&self) -> Result<Option<String>, LlmError> {
        match &self.cfg.api_key_name {
            None => Ok(None),
            Some(name) => self
                .secrets
                .get_secret(name)
                .filter(|k| !k.trim().is_empty())
                .map(Some)
                .ok_or_else(|| LlmError::Auth("未设置 API Key".into())),
        }
    }

    /// 发一次请求，429 / 5xx / 连接失败按指数退避重试。
    async fn send(
        &self,
        body: &str,
        key: Option<&str>,
        meter: &Meter,
    ) -> Result<String, SendError> {
        let mut attempt = 0u32;
        loop {
            let retry_after = match self.send_once(body, key, meter).await {
                Ok(text) => return Ok(text),
                Err(Attempt::Retry { after, last }) => {
                    if attempt >= self.cfg.max_retries || after.is_some_and(|d| d > MAX_RETRY_AFTER)
                    {
                        return Err(SendError::Llm(last));
                    }
                    after
                }
                Err(Attempt::Fatal(e)) => return Err(e),
            };
            let backoff = self
                .cfg
                .backoff_base
                .saturating_mul(2u32.saturating_pow(attempt));
            let start = Instant::now();
            tokio::time::sleep(retry_after.unwrap_or(backoff).min(MAX_RETRY_AFTER)).await;
            meter.update(|m| {
                m.retries += 1;
                m.retry_wait_ms += start.elapsed().as_millis() as u64;
            });
            attempt += 1;
        }
    }

    async fn send_once(
        &self,
        body: &str,
        key: Option<&str>,
        meter: &Meter,
    ) -> Result<String, Attempt> {
        let mut rb = self
            .client
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
        if let Some(k) = key {
            rb = rb.bearer_auth(k);
        }
        let request = rb.build().map_err(|_| {
            Attempt::Fatal(SendError::Llm(LlmError::Other(
                "请检查接口地址和凭据格式".into(),
            )))
        })?;
        meter.update(|m| {
            m.http_requests += 1;
            // 调用方可能在等待应答时取消，只有收到有效用量才撤销缺失标记。
            m.usage_missing += 1;
            m.request_chars += body.chars().count() as u64;
        });
        let start = Instant::now();
        let result = async {
            let resp = self.client.execute(request).await?;
            let status = resp.status();
            let after = crate::retry_after(&resp);
            resp.text().await.map(|text| (status, after, text))
        }
        .await;
        meter.response(
            start.elapsed(),
            result.as_ref().ok().map(|(_, _, s)| s.as_str()),
        );
        let (status, after, text) = result.map_err(network_error)?;
        classify(status, after, text)
    }
}

enum Attempt {
    Retry {
        after: Option<Duration>,
        last: LlmError,
    },
    Fatal(SendError),
}

fn classify(status: StatusCode, after: Option<Duration>, text: String) -> Result<String, Attempt> {
    if status.is_success() {
        return Ok(text);
    }
    let code = status.as_u16();
    Err(match code {
        401 | 403 => Attempt::Fatal(SendError::Llm(LlmError::Auth(format!(
            "接口拒绝了 API Key（HTTP {code}）"
        )))),
        429 => Attempt::Retry {
            after,
            last: LlmError::RateLimited {
                retry_after_ms: after
                    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            },
        },
        500..=599 => Attempt::Retry {
            after,
            last: LlmError::Unavailable(format!("服务端出错（HTTP {code}）")),
        },
        300..=399 => Attempt::Fatal(SendError::Llm(LlmError::Other(
            "接口返回重定向，请检查并确认最终接口地址".into(),
        ))),
        400 | 422 if text.to_ascii_lowercase().contains("reasoning_effort") => {
            Attempt::Fatal(SendError::UnsupportedEffort(code))
        }
        400 | 422 if !mentions_thinking_switch(&text) && mentions_json_mode(&text) => {
            Attempt::Fatal(SendError::Unsupported(code))
        }
        400 | 422 => Attempt::Fatal(SendError::Rejected(LlmError::Other(client_error(
            code, &text,
        )))),
        _ => Attempt::Fatal(SendError::Llm(LlmError::Other(client_error(code, &text)))),
    })
}

fn mentions_thinking_switch(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("chat_template_kwargs") || t.contains("enable_thinking")
}

/// 正文是否在说“不认 response_format / json_schema”（只有这种 4xx 才降级）。
fn mentions_json_mode(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "response_format",
        "json_schema",
        "json_object",
        "structured output",
        "guided_json",
    ]
    .iter()
    .any(|k| t.contains(k))
}

fn client_error(code: u16, text: &str) -> String {
    let t = text.to_lowercase();
    let too_long = [
        "context length",
        "context window",
        "maximum context",
        "too many tokens",
        "too long",
    ]
    .iter()
    .any(|k| t.contains(k));
    match code {
        _ if too_long => format!("请求超出模型上下文长度（HTTP {code}），请换上下文更长的模型"),
        404 => "接口地址或模型名不对（HTTP 404）".into(),
        413 => "请求太大，接口拒收（HTTP 413）".to_string(),
        _ => format!("接口拒绝了请求（HTTP {code}）"),
    }
}

/// 只重试明确未连上的请求，提交后断线可能已经计费。
fn network_error(e: reqwest::Error) -> Attempt {
    if e.is_timeout() {
        return Attempt::Fatal(SendError::Llm(LlmError::Network("请求超时".into())));
    }
    if !e.is_connect() {
        return Attempt::Fatal(SendError::Llm(LlmError::Network(
            "请求中断，计费结果不明，请核对服务账单".into(),
        )));
    }
    Attempt::Retry {
        after: None,
        last: LlmError::Network("连不上接口地址".into()),
    }
}
