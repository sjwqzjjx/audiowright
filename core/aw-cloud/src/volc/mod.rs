// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 火山引擎（豆包语音合成）TTS 客户端（设计 §6）。
//!
//! **未经真实接口验证**：按公开的“HTTP 非流式语音合成”文档实现（appid、access token、cluster、
//! voice_type、encoding=pcm、rate=24000、speed_ratio、emotion），测试只用按文档构造的夹具回放。
//! 等有凭据后补冒烟测试。接口地址不写在代码里，由调用方配置。
//!
//! 凭据（appid、access token）每次请求时从 `SecretStore` 按名字取，只放进请求头和请求体，
//! 不进日志和错误信息。同时在飞的请求不超过 `concurrency`；5xx / 可重试业务码指数退避。
//! 限流（429 / 并发超限）不在这里重试：返回 `RateLimited`（带 Retry-After），由渲染器统一退避、
//! 降低并发并控制总次数与总时长，避免每个通道各自重试把请求数放大。

mod body;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Semaphore;

use crate::{SecretStore, runtime};

pub use body::{volc_emotion, volc_emotion_scale};

/// 请求和返回的采样率（单声道 16 bit PCM）。
pub const VOLC_SAMPLE_RATE: u32 = 24_000;
/// 单次请求文本上限（UTF-8 字节，接口文档）。
pub const VOLC_MAX_TEXT_BYTES: usize = 1024;
/// 客户端自己重试（5xx 等）时单次退避最多等这么久。
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq)]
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
    /// 5xx / 可重试业务码 / 连接失败的重试次数（限流不重试）。
    pub max_retries: u32,
    /// 第 n 次重试前等 `backoff_base * 2^n`。
    pub backoff_base: Duration,
    /// 同时在飞的请求数上限（默认 4）。
    pub concurrency: usize,
}

impl std::fmt::Debug for VolcConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolcConfig").finish_non_exhaustive()
    }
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
#[derive(Clone, PartialEq)]
pub struct VolcRequest {
    pub text: String,
    /// 火山音色（不带 `volc:` 前缀），例如 `BV700_streaming`。
    pub voice_type: String,
    pub emotion: Option<String>,
    pub emotion_scale: Option<u8>,
    /// 语速 0.2–3，默认 1。
    pub speed_ratio: f32,
}

impl std::fmt::Debug for VolcRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolcRequest")
            .field("text_chars", &self.text.chars().count())
            .finish_non_exhaustive()
    }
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
    /// 被限流（HTTP 429 或并发超限业务码）。客户端不重试，交给调用方统一退避；
    /// `retry_after` 是服务端 Retry-After 头建议的等待（没有时为 None）。
    #[error("火山引擎限流（并发超限）")]
    RateLimited { retry_after: Option<Duration> },
    #[error("火山引擎没有这个音色：{0}（请检查音色名和 cluster）")]
    VoiceNotFound(String),
    #[error("文本太长：{0}")]
    TextTooLong(String),
    #[error("{0}")]
    InvalidText(String),
    #[error("{0}")]
    Unavailable(String),
    /// 单次模式只报告可重试的拒绝，由调度器控制总次数和等待。
    #[error("火山引擎暂时不可用，请稍后再试")]
    Retryable { retry_after: Option<Duration> },
    #[error("{0}，计费结果不明，已停止重试，请先核对服务账单")]
    BillingUnknown(String),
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

type BeforeSend = Box<dyn FnOnce() -> bool + Send>;

/// 客户端实例累计的 HTTP 尝试，包含出错和取消的请求，不含本地校验失败。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolcMetrics {
    pub http_requests: u64,
    pub request_chars: u64,
    pub http_ms: u64,
}

struct HttpTimer<'a>(&'a Inner, Instant);

impl Drop for HttpTimer<'_> {
    fn drop(&mut self) {
        self.0
            .http_us
            .fetch_add(self.1.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

struct Inner {
    cfg: VolcConfig,
    secrets: Arc<dyn SecretStore>,
    client: reqwest::Client,
    permits: Semaphore,
    http_requests: AtomicU64,
    request_chars: AtomicU64,
    http_us: AtomicU64,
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
            // 307/308 会把正文、appid 和 token 一并转发到新地址。
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(cfg.timeout)
            .build()
            .map_err(|_| VolcError::Other("网络客户端初始化失败".into()))?;
        let permits = Semaphore::new(cfg.concurrency.max(1));
        Ok(Self(Arc::new(Inner {
            cfg,
            secrets,
            client,
            permits,
            http_requests: AtomicU64::new(0),
            request_chars: AtomicU64::new(0),
            http_us: AtomicU64::new(0),
        })))
    }

    /// 合成一句。返回的 future 被丢弃时请求随之取消。
    pub async fn synthesize(&self, req: VolcRequest) -> Result<VolcAudio, VolcError> {
        self.run(req, None).await
    }

    /// 渲染器使用单次模式，避免服务忙、限流交替出现时多层重试相乘。
    pub async fn synthesize_once(&self, req: VolcRequest) -> Result<VolcAudio, VolcError> {
        self.synthesize_once_if(req, || true).await
    }

    /// 在凭据、并发和请求格式检查后，提交前与取消方原子交接。返回 false 时不发 HTTP。
    pub async fn synthesize_once_if(
        &self,
        req: VolcRequest,
        before_send: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<VolcAudio, VolcError> {
        self.run(req, Some((reqid(), Box::new(before_send)))).await
    }

    /// 渲染器每次预留产生独立的随机编号，用作服务端 reqid 以便按单笔核账。
    pub async fn synthesize_reserved(
        &self,
        req: VolcRequest,
        id: String,
        before_send: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<VolcAudio, VolcError> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(VolcError::Other("云端预留编号无效".into()));
        }
        self.run(req, Some((id, Box::new(before_send)))).await
    }

    pub fn metrics(&self) -> VolcMetrics {
        VolcMetrics {
            http_requests: self.0.http_requests.load(Ordering::Relaxed),
            request_chars: self.0.request_chars.load(Ordering::Relaxed),
            http_ms: self.0.http_us.load(Ordering::Relaxed) / 1000,
        }
    }

    async fn run(
        &self,
        req: VolcRequest,
        dispatch: Option<(String, BeforeSend)>,
    ) -> Result<VolcAudio, VolcError> {
        if req.text.len() > VOLC_MAX_TEXT_BYTES {
            return Err(VolcError::TextTooLong(format!(
                "这句有 {} 字节，火山引擎单次最多 {VOLC_MAX_TEXT_BYTES} 字节",
                req.text.len()
            )));
        }
        let inner = Arc::clone(&self.0);
        let sent = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&sent);
        let task = runtime::spawn(async move { inner.synthesize(req, dispatch, &flag).await })
            .map_err(|e| VolcError::Other(e.to_string()))?;
        match task.await {
            Ok(r) => r,
            Err(e) => Err(join_failure(
                sent.load(Ordering::Acquire),
                matches!(e, crate::LlmError::Cancelled),
            )),
        }
    }
}

/// 发 HTTP 前的取消门，和“已经发出”标记（任务异常中断时据此判断计费是否不明）。
struct Gate<'a> {
    before_send: Option<BeforeSend>,
    sent: &'a AtomicBool,
}

/// 请求任务没有正常返回（panic 或运行时关闭）。只有 HTTP 已经发出时计费结果才不明；
/// 还没发出就中断的不可能扣费，不能记成待核账。
fn join_failure(sent: bool, cancelled: bool) -> VolcError {
    match (sent, cancelled) {
        (true, _) => VolcError::BillingUnknown("请求任务意外中断".into()),
        (false, true) => VolcError::Cancelled,
        (false, false) => VolcError::Other("请求任务意外中断（请求尚未发出，没有计费）".into()),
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
    async fn synthesize(
        &self,
        req: VolcRequest,
        mut dispatch: Option<(String, BeforeSend)>,
        sent: &AtomicBool,
    ) -> Result<VolcAudio, VolcError> {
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
        let single = dispatch.is_some();
        let mut attempt = 0u32;
        loop {
            let (id, before_send) = match dispatch.take() {
                Some((id, gate)) => (id, Some(gate)),
                None => (reqid(), None),
            };
            let body = body::request_body(&self.cfg, &app_id, &token, &id, &req);
            let mut retry_after = None;
            let last = match self
                .send_once(
                    body,
                    &token,
                    &app_id,
                    &req,
                    &mut retry_after,
                    Gate { before_send, sent },
                )
                .await
            {
                body::Outcome::Audio(a) => return Ok(a),
                body::Outcome::Fatal(e) => return Err(e),
                body::Outcome::Retry(_) if single => {
                    return Err(VolcError::Retryable { retry_after });
                }
                body::Outcome::Retry(e) => e,
            };
            if attempt >= self.cfg.max_retries || retry_after.is_some_and(|d| d > MAX_BACKOFF) {
                return Err(last);
            }
            let wait = self
                .cfg
                .backoff_base
                .saturating_mul(2u32.saturating_pow(attempt));
            tokio::time::sleep(wait.min(MAX_BACKOFF).max(retry_after.unwrap_or_default())).await;
            attempt += 1;
        }
    }

    async fn send_once(
        &self,
        body: String,
        token: &str,
        app_id: &str,
        req: &VolcRequest,
        retry_after: &mut Option<Duration>,
        gate: Gate<'_>,
    ) -> body::Outcome {
        let request = self
            .client
            .post(self.cfg.endpoint.trim())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            // 文档要求 Bearer 后用分号。
            .header(reqwest::header::AUTHORIZATION, format!("Bearer;{token}"))
            .body(body)
            .build();
        let Ok(request) = request else {
            return body::Outcome::Fatal(VolcError::Unavailable("请检查接口地址和凭据格式".into()));
        };
        if gate.before_send.is_some_and(|send| !send()) {
            return body::Outcome::Fatal(VolcError::Cancelled);
        }
        gate.sent.store(true, Ordering::Release);
        self.http_requests.fetch_add(1, Ordering::Relaxed);
        self.request_chars
            .fetch_add(req.text.chars().count() as u64, Ordering::Relaxed);
        let _timer = HttpTimer(self, Instant::now());
        let resp = match self.client.execute(request).await {
            Ok(r) => r,
            Err(e) if e.is_connect() => {
                return body::Outcome::Retry(VolcError::Network("连不上火山引擎接口地址".into()));
            }
            Err(_) => {
                return body::Outcome::Fatal(VolcError::BillingUnknown(
                    "请求超时或连接中断".into(),
                ));
            }
        };
        let status = resp.status().as_u16();
        *retry_after = crate::retry_after(&resp);
        if status == 429 {
            return body::Outcome::Fatal(VolcError::RateLimited {
                retry_after: *retry_after,
            });
        }
        if matches!(status, 401 | 403 | 300..=399) {
            return body::classify(status, "", "");
        }
        let Ok(text) = resp.text().await else {
            return body::Outcome::Fatal(VolcError::BillingUnknown("读取响应中断".into()));
        };
        let voice = &req.voice_type;
        let safe_voice = if voice.len() <= 80
            && voice
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !voice.contains(token)
            && !voice.contains(app_id)
        {
            voice
        } else {
            "已隐藏"
        };
        match body::classify(status, &text, safe_voice) {
            body::Outcome::Fatal(VolcError::RateLimited { .. }) => {
                body::Outcome::Fatal(VolcError::RateLimited {
                    retry_after: *retry_after,
                })
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_failure_before_http_is_not_billing_unknown() {
        assert_eq!(join_failure(false, true), VolcError::Cancelled);
        assert!(matches!(join_failure(false, false), VolcError::Other(_)));
        assert!(matches!(
            join_failure(true, false),
            VolcError::BillingUnknown(_)
        ));
        assert!(matches!(
            join_failure(true, true),
            VolcError::BillingUnknown(_)
        ));
    }
}
