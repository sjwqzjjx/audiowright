// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! LLM 引擎接口（设计 §5）。产品里由 OpenAI 兼容接口实现（测试里有假的），
//! 选角只通过它调用。

use std::collections::HashMap;

/// 一次要求输出 JSON 的请求。`schema_json` 是固定字段顺序的原样字符串，
/// 实现方不得解析后重新序列化（约束解码按书写顺序生成，见 M0 ④）。
#[derive(Clone, PartialEq)]
pub struct LlmJsonRequest {
    pub system: String,
    pub user: String,
    /// schema 的名字（OpenAI `json_schema.name`，只含字母数字下划线）。
    pub schema_name: String,
    pub schema_json: String,
    pub max_tokens: u32,
    pub temperature: f32,
    pub seed: Option<u64>,
    /// 不需要思考、直接作答就够的请求。接口不支持关闭思考时照常作答，只是慢一些。
    pub quick: bool,
}

impl std::fmt::Debug for LlmJsonRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmJsonRequest")
            .field("system_chars", &self.system.chars().count())
            .field("user_chars", &self.user.chars().count())
            .field("schema_json_chars", &self.schema_json.chars().count())
            .finish_non_exhaustive()
    }
}

/// LLM 调用失败。文案是中文，可以直接显示；不含 API Key。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LlmError {
    /// 服务不可用（模型没加载、服务端 5xx 重试用尽等）。
    #[error("LLM 不可用：{0}")]
    Unavailable(String),
    /// 输出不是合格的 JSON。
    #[error("LLM 输出不合格：{0}")]
    InvalidOutput(String),
    /// 被限流，重试用尽。`retry_after_ms` 是服务端建议的等待时间（没有时为 0）。
    #[error("请求太频繁，被服务商限流")]
    RateLimited { retry_after_ms: u64 },
    #[error("鉴权失败：{0}")]
    Auth(String),
    #[error("网络错误：{0}")]
    Network(String),
    #[error("已取消")]
    Cancelled,
    #[error("LLM 调用失败：{0}")]
    Other(String),
}

/// 同时发出的请求数上限。
pub const MAX_PARALLEL: usize = 3;

/// 实现方在 future 被丢弃时应停止请求。
#[async_trait::async_trait]
pub trait LlmEngine: Send + Sync {
    /// 返回模型输出的 JSON 文本（已去掉思考段和代码围栏）。是否符合 schema 由调用方校验。
    async fn complete_json(&self, req: LlmJsonRequest) -> Result<String, LlmError>;

    /// 最多同时发几个请求（1 到 [`MAX_PARALLEL`]）。本机模型只能排队，默认 1。
    fn parallel(&self) -> usize {
        1
    }
}

/// 按名字取密钥（App 里由 Swift 从钥匙串读）。取不到返回 None。
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, name: &str) -> Option<String>;
}

/// 固定的密钥表：测试和评测命令用。
#[derive(Default)]
pub struct StaticSecrets(HashMap<String, String>);

impl StaticSecrets {
    pub fn new<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }
}

impl SecretStore for StaticSecrets {
    fn get_secret(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}
