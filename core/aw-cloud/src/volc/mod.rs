// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 火山引擎（豆包语音合成）TTS 客户端（设计 §6）。
//!
//! **未经真实接口验证**：按公开的“HTTP 非流式语音合成”文档实现（appid、access token、cluster、
//! voice_type、encoding=pcm、rate=24000、speed_ratio、emotion），测试只用按文档构造的夹具回放。
//! 等有凭据后补冒烟测试。接口地址不写在代码里，由调用方配置。
//!
//! 凭据（appid、access token）每次请求时从 `SecretStore` 按名字取，只放进请求头和请求体，
//! 不进日志和错误信息。同时在飞的请求不超过 `concurrency`；429 / 5xx / 可重试业务码指数退避。

mod body;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Semaphore;

use crate::{SecretStore, runtime};

pub use body::{volc_emotion, volc_emotion_scale};

/// 请求和返回的采样率（单声道 16 bit PCM）。
pub const VOLC_SAMPLE_RATE: u32 = 24_000;
/// 单次请求文本上限（UTF-8 字节，接口文档）。
pub const VOLC_MAX_TEXT_BYTES: usize = 1024;
/// 服务端建议的退避最多等这么久。
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub struct VolcConfig {
    /// 完整的接口地址（`.../api/v1/tts`）。不在代码里写死，由设置提供。
    pub endpoint: String,
    /// 业务集群；标准音色是 `volcano_tts`。
    pub cluster: String,
    /// 钥匙串里 appid 的名字。
    pub app_id_name: String,
    /// 钥匙串里 access token 的名字。
    pub token_name: String,
    /// 请求里的 user.uid（任意非空值，用于服务端日志追溯）。
    pub uid: String,
    /// 单次请求超时（接口本身 60 s 超时）。
    pub timeout: Duration,
    /// 429 / 5xx / 可重试业务码的重试次数。
    pub max_retries: u32,
    /// 第 n 次重试前等 `backoff_base * 2^n`。
    pub backoff_base: Duration,
    /// 同时在飞的请求数上限（默认 4）。
    pub concurrency: usize,
}

impl VolcConfig {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            cluster: "volcano_tts".into(),
            app_id_name: "volc.appid".into(),
            token_name: "volc.access_token".into(),
            uid: "audiowright".into(),
            timeout: Duration::from_secs(60),
            max_retries: 3,
            backoff_base: Duration::from_millis(500),
            concurrency: 4,
        }
    }
}

/// 一次合成请求。`emotion` 是火山的情绪名（见 [`volc_emotion`]），None 不传。
#[derive(Debug, Clone, PartialEq)]
pub struct VolcRequest {
    pub text: String,
    /// 火山音色（不带 `volc:` 前缀），例如 `BV700_streaming`。
    pub voice_type: String,
    pub emotion: Option<String>,
    pub emotion_scale: Option<u8>,
    /// 语速 0.2–3，默认 1。
    pub speed_ratio: f32,
}

/// 24 kHz 单声道 Float32 采样。
#[derive(Debug, Clone, PartialEq)]
pub struct VolcAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// 文案是中文、不含凭据。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VolcError {
    #[error("火山引擎鉴权失败：{0}")]
    Auth(String),
    #[error("火山引擎限流（并发超限），重试后仍失败")]
    RateLimited,
    #[error("火山引擎没有这个音色：{0}（请检查音色名和 cluster）")]
    VoiceNotFound(String),
    #[error("文本太长：{0}")]
    TextTooLong(String),
    #[error("{0}")]
    InvalidText(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("网络错误：{0}")]
    Network(String),
    #[error("已取消")]
    Cancelled,
    #[error("火山引擎调用失败：{0}")]
    Other(String),
}

impl VolcError {
    /// 不是这一句的问题、换句子也不会好（凭据错、服务不可用、连不上）：渲染器应暂停等用户处理。
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Auth(_) | Self::Unavailable(_) | Self::Network(_)
        )
    }
}

pub struct VolcTts(Arc<Inner>);

struct Inner {
    cfg: VolcConfig,
    secrets: Arc<dyn SecretStore>,
    client: reqwest::Client,
    permits: Semaphore,
}

impl VolcTts {
    pub fn new(cfg: VolcConfig, secrets: Arc<dyn SecretStore>) -> Result<Self, VolcError> {
        let endpoint = cfg.endpoint.trim();
        if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
            return Err(VolcError::Other(
                "接口地址要以 http:// 或 https:// 开头".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .build()
            .map_err(|e| VolcError::Other(format!("网络客户端初始化失败：{e}")))?;
        let permits = Semaphore::new(cfg.concurrency.max(1));
        Ok(Self(Arc::new(Inner {
            cfg,
            secrets,
            client,
            permits,
        })))
    }

    /// 合成一句。返回的 future 被丢弃时请求随之取消。
    pub async fn synthesize(&self, req: VolcRequest) -> Result<VolcAudio, VolcError> {
        if req.text.len() > VOLC_MAX_TEXT_BYTES {
            return Err(VolcError::TextTooLong(format!(
                "这句有 {} 字节，火山引擎单次最多 {VOLC_MAX_TEXT_BYTES} 字节",
                req.text.len()
            )));
        }
        let inner = Arc::clone(&self.0);
        let task = runtime::spawn(async move { inner.synthesize(req).await })
            .map_err(|e| VolcError::Other(e.to_string()))?;
        match task.await {
            Ok(r) => r,
            Err(crate::LlmError::Cancelled) => Err(VolcError::Cancelled),
            Err(e) => Err(VolcError::Other(e.to_string())),
        }
    }
}

fn secret(store: &dyn SecretStore, name: &str) -> Option<String> {
    store.get_secret(name).filter(|v| !v.trim().is_empty())
}

/// 每次请求唯一的 reqid（时间 + 进程内计数）。
fn reqid() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("aw-{nanos:x}-{:x}", NEXT.fetch_add(1, Ordering::Relaxed))
}

impl Inner {
    async fn synthesize(&self, req: VolcRequest) -> Result<VolcAudio, VolcError> {
        let (Some(app_id), Some(token)) = (
            secret(self.secrets.as_ref(), &self.cfg.app_id_name),
            secret(self.secrets.as_ref(), &self.cfg.token_name),
        ) else {
            return Err(VolcError::Auth(
                "还没有填写火山引擎凭据（appid 和 access token）".into(),
            ));
        };
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| VolcError::Cancelled)?;
        let mut attempt = 0u32;
        loop {
            let body = body::request_body(&self.cfg, &app_id, &token, &reqid(), &req);
            let last = match self.send_once(body, &token, &app_id, &req.voice_type).await {
                body::Outcome::Audio(a) => return Ok(a),
                body::Outcome::Fatal(e) => return Err(e),
                body::Outcome::Retry(e) => e,
            };
            if attempt >= self.cfg.max_retries {
                return Err(last);
            }
            let wait = self.cfg.backoff_base * 2u32.saturating_pow(attempt);
            tokio::time::sleep(wait.min(MAX_BACKOFF)).await;
            attempt += 1;
        }
    }

    async fn send_once(
        &self,
        body: String,
        token: &str,
        app_id: &str,
        voice: &str,
    ) -> body::Outcome {
        let resp = self
            .client
            .post(self.cfg.endpoint.trim())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            // 文档要求 `Bearer;<token>`（分号，不是空格）
            .header(reqwest::header::AUTHORIZATION, format!("Bearer;{token}"))
            .body(body)
            .send()
            .await;
        let resp = match resp {
            Ok(r) => r,
            Err(e) => return network(&e),
        };
        let status = resp.status().as_u16();
        match resp.text().await {
            Ok(text) => body::classify(status, &text, voice, &[token, app_id]),
            Err(e) => network(&e),
        }
    }
}

/// 超时不重试（已经等了很久）；连接失败重试。
fn network(e: &reqwest::Error) -> body::Outcome {
    if e.is_timeout() {
        return body::Outcome::Fatal(VolcError::Network("请求超时".into()));
    }
    let message = if e.is_connect() {
        "连不上火山引擎接口地址"
    } else {
        "请求失败"
    };
    body::Outcome::Retry(VolcError::Network(message.into()))
}
