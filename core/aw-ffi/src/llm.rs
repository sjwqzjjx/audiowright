// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! LLM 引擎与钥匙串接口（设计 §5）。选角只用 OpenAI 兼容接口：`openai_compatible_engine`
//! 拿 Rust 的 OpenAI 兼容客户端；`LlmEngine` 仍可由 Swift 实现（测试与界面冒烟的假引擎）；
//! `SecretStore` 由 Swift 实现，从钥匙串按名字取 API Key。

use std::sync::Arc;
use std::time::Duration;

/// 一次要求输出 JSON 的请求。`schema_json` 是固定字段顺序的原样字符串：实现方
/// 不要解析后重新序列化（约束解码按书写顺序生成）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LlmJsonRequest {
    pub system: String,
    pub user: String,
    /// schema 的名字（只含字母数字下划线）。
    pub schema_name: String,
    pub schema_json: String,
    pub max_tokens: u32,
    pub temperature: f32,
    pub seed: Option<u64>,
    /// 不需要思考、直接作答就够的请求。实现方可以忽略。
    #[uniffi(default = false)]
    pub quick: bool,
}

/// LLM 调用失败。文案是中文，可以直接显示；不含 API Key。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum LlmError {
    #[error("LLM 不可用：{message}")]
    Unavailable { message: String },
    #[error("LLM 输出不合格：{detail}")]
    InvalidOutput { detail: String },
    #[error("请求太频繁，被服务商限流")]
    RateLimited { retry_after_ms: u64 },
    #[error("鉴权失败：{message}")]
    Auth { message: String },
    #[error("网络错误：{message}")]
    Network { message: String },
    #[error("已取消")]
    Cancelled,
    #[error("LLM 调用失败：{message}")]
    Other { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for LlmError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Other { message: e.reason }
    }
}

impl From<aw_cloud::LlmError> for LlmError {
    fn from(e: aw_cloud::LlmError) -> Self {
        use aw_cloud::LlmError as E;
        match e {
            E::Unavailable(message) => Self::Unavailable { message },
            E::InvalidOutput(detail) => Self::InvalidOutput { detail },
            E::RateLimited { retry_after_ms } => Self::RateLimited { retry_after_ms },
            E::Auth(message) => Self::Auth { message },
            E::Network(message) => Self::Network { message },
            E::Cancelled => Self::Cancelled,
            E::Other(message) => Self::Other { message },
        }
    }
}

impl From<LlmError> for aw_cloud::LlmError {
    fn from(e: LlmError) -> Self {
        match e {
            LlmError::Unavailable { message } => Self::Unavailable(message),
            LlmError::InvalidOutput { detail } => Self::InvalidOutput(detail),
            LlmError::RateLimited { retry_after_ms } => Self::RateLimited { retry_after_ms },
            LlmError::Auth { message } => Self::Auth(message),
            LlmError::Network { message } => Self::Network(message),
            LlmError::Cancelled => Self::Cancelled,
            LlmError::Other { message } => Self::Other(message),
        }
    }
}

fn to_core(r: LlmJsonRequest) -> aw_cloud::LlmJsonRequest {
    aw_cloud::LlmJsonRequest {
        system: r.system,
        user: r.user,
        schema_name: r.schema_name,
        schema_json: r.schema_json,
        max_tokens: r.max_tokens,
        temperature: r.temperature,
        seed: r.seed,
        quick: r.quick,
    }
}

fn from_core(r: aw_cloud::LlmJsonRequest) -> LlmJsonRequest {
    LlmJsonRequest {
        system: r.system,
        user: r.user,
        schema_name: r.schema_name,
        schema_json: r.schema_json,
        max_tokens: r.max_tokens,
        temperature: r.temperature,
        seed: r.seed,
        quick: r.quick,
    }
}

/// 实现方在 future 被丢弃（Swift Task 取消）时应停止生成。
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait LlmEngine: Send + Sync {
    /// 返回模型输出的 JSON 文本（去掉思考段和代码围栏）。是否符合 schema 由选角校验。
    async fn complete_json(&self, request: LlmJsonRequest) -> Result<String, LlmError>;

    /// 最多同时发几个请求（1–3，超出的按边界算）。Swift 实现默认 1。
    fn parallel(&self) -> u32;
}

/// 按名字取密钥（钥匙串）。取不到返回 nil。
#[uniffi::export(with_foreign)]
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, name: String) -> Option<String>;
}

/// FFI 的引擎 → 选角用的 `aw_cloud::LlmEngine`。
pub(crate) struct ToCore(pub Arc<dyn LlmEngine>);

#[async_trait::async_trait]
impl aw_cloud::LlmEngine for ToCore {
    async fn complete_json(
        &self,
        req: aw_cloud::LlmJsonRequest,
    ) -> Result<String, aw_cloud::LlmError> {
        Ok(self.0.complete_json(from_core(req)).await?)
    }

    fn parallel(&self) -> usize {
        self.0.parallel() as usize
    }
}

struct FromCore(Arc<dyn aw_cloud::LlmEngine>);

#[async_trait::async_trait]
impl LlmEngine for FromCore {
    async fn complete_json(&self, request: LlmJsonRequest) -> Result<String, LlmError> {
        Ok(self.0.complete_json(to_core(request)).await?)
    }

    fn parallel(&self) -> u32 {
        u32::try_from(self.0.parallel()).unwrap_or(1)
    }
}

struct Secrets(Arc<dyn SecretStore>);

impl aw_cloud::SecretStore for Secrets {
    fn get_secret(&self, name: &str) -> Option<String> {
        self.0.get_secret(name.to_string())
    }
}

/// OpenAI 兼容接口的配置。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenAiCompatConfig {
    /// 例如 "https://api.deepseek.com/v1"（不含 /chat/completions）。
    pub base_url: String,
    pub model: String,
    /// 钥匙串里的密钥名；nil 表示不需要 key（本机 Ollama 等）。
    pub api_key_name: Option<String>,
    /// 单次请求超时，0 取默认 120 s。
    pub timeout_ms: u32,
    /// 支持思考档位的接口传 "low" 等；nil 不传。
    pub reasoning_effort: Option<String>,
    /// 传 `chat_template_kwargs.enable_thinking = false`（Qwen 系列）。
    pub disable_thinking: bool,
    /// 选角时最多同时判几章（1–3，超出的按边界算）。
    #[uniffi(default = 1)]
    pub parallel: u32,
}

/// OpenAI 兼容客户端（json_schema → json_object → 纯提示词降级、429/5xx 退避重试）。
/// 地址或模型名不合法时报 `Other`；Key 在每次请求时从 `secrets` 取。
#[uniffi::export]
pub fn openai_compatible_engine(
    config: OpenAiCompatConfig,
    secrets: Arc<dyn SecretStore>,
) -> Result<Arc<dyn LlmEngine>, LlmError> {
    let mut cfg = aw_cloud::OpenAiConfig::new(config.base_url, config.model);
    cfg.api_key_name = config.api_key_name;
    if config.timeout_ms > 0 {
        cfg.timeout = Duration::from_millis(u64::from(config.timeout_ms));
    }
    cfg.reasoning_effort = config.reasoning_effort;
    cfg.disable_thinking = config.disable_thinking;
    cfg.parallel = (config.parallel as usize).clamp(1, aw_cloud::MAX_PARALLEL);
    let engine = aw_cloud::OpenAiCompatEngine::new(cfg, Arc::new(Secrets(secrets)))?;
    Ok(Arc::new(FromCore(Arc::new(engine))))
}
