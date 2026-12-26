// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! chat/completions 的请求体与响应解析。schema 用 `RawValue` 原样嵌入，不经 JSON 往返。

use serde::Serialize;
use serde_json::value::RawValue;

use crate::{LlmError, LlmJsonRequest};

use super::{JsonMode, OpenAiConfig};

/// 所有档位都加在 system 末尾。
const JSON_ONLY: &str = "只输出 JSON，不要输出解释、Markdown 或思考过程。";
/// json_object / 纯提示词档：接口不接收 schema，写进提示词。
const SCHEMA_INTRO: &str =
    "输出必须是一个符合下面 JSON Schema 的 JSON 对象（字段按 schema 里的顺序书写）：";

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Serialize)]
struct SchemaSpec<'a> {
    name: &'a str,
    strict: bool,
    schema: &'a RawValue,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ResponseFormat<'a> {
    JsonSchema { json_schema: SchemaSpec<'a> },
    JsonObject,
}

#[derive(Serialize)]
struct TemplateKwargs {
    enable_thinking: bool,
}

#[derive(Serialize)]
struct ChatBody<'a> {
    model: &'a str,
    messages: [Message<'a>; 2],
    max_tokens: u32,
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ResponseFormat<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<TemplateKwargs>,
}

/// 思考型模型的推理 token 也算进 `max_tokens`：没关思考时在调用方给的上限上再加这么多。
/// 实测推理一般 400–1800 token；偶尔想个没完，有这个上限能较快截断再重试。
pub const REASONING_ALLOWANCE: u32 = 4096;

/// 构造请求体（JSON 文本）。schema 不是合法 JSON 时报 `Other`。
pub fn request_body(
    cfg: &OpenAiConfig,
    mode: JsonMode,
    req: &LlmJsonRequest,
) -> Result<String, LlmError> {
    let schema: Box<RawValue> = RawValue::from_string(req.schema_json.clone())
        .map_err(|e| LlmError::Other(format!("schema 不是合法的 JSON：{e}")))?;
    let system = match mode {
        JsonMode::JsonSchema => format!("{}\n\n{JSON_ONLY}", req.system),
        JsonMode::JsonObject | JsonMode::Prompt => format!(
            "{}\n\n{JSON_ONLY}{SCHEMA_INTRO}\n{}",
            req.system, req.schema_json
        ),
    };
    let response_format = match mode {
        JsonMode::JsonSchema => Some(ResponseFormat::JsonSchema {
            json_schema: SchemaSpec {
                name: &req.schema_name,
                strict: true,
                schema: &schema,
            },
        }),
        JsonMode::JsonObject => Some(ResponseFormat::JsonObject),
        JsonMode::Prompt => None,
    };
    let body = ChatBody {
        model: &cfg.model,
        messages: [
            Message {
                role: "system",
                content: &system,
            },
            Message {
                role: "user",
                content: &req.user,
            },
        ],
        // `quick` 只是请求关闭思考，接口可能不理会，仍留出余量
        max_tokens: if cfg.disable_thinking {
            req.max_tokens
        } else {
            req.max_tokens.saturating_add(REASONING_ALLOWANCE)
        },
        temperature: req.temperature,
        seed: req.seed,
        response_format,
        reasoning_effort: cfg.reasoning_effort.as_deref(),
        chat_template_kwargs: (cfg.disable_thinking || req.quick).then_some(TemplateKwargs {
            enable_thinking: false,
        }),
    };
    serde_json::to_string(&body).map_err(|e| LlmError::Other(e.to_string()))
}

/// `finish_reason = length` 时 InvalidOutput 的文案（调用方据此加大 max_tokens 重试）。
pub const TRUNCATED_MESSAGE: &str = "输出超过长度上限被截断";

/// 从 chat/completions 响应里取第一条回答的文字，再抽出 JSON。
pub fn parse_response(text: &str) -> Result<String, LlmError> {
    let v: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| LlmError::Other("服务返回的不是 JSON 响应".into()))?;
    let choice = &v["choices"][0];
    if choice["finish_reason"] == "length" {
        return Err(LlmError::InvalidOutput(TRUNCATED_MESSAGE.into()));
    }
    let content = choice["message"]["content"]
        .as_str()
        .ok_or_else(|| LlmError::InvalidOutput("响应里没有回答内容".into()))?;
    super::extract_json(content)
}

/// 去掉 `<think>…</think>` 段和 Markdown 代码围栏，取第一个 `{` 到最后一个 `}`，
/// 并确认是合法 JSON。这是确定性清理，不“修复”模型输出。
pub fn extract_json(raw: &str) -> Result<String, LlmError> {
    let mut text = raw.to_string();
    while let Some(start) = text.find("<think>") {
        match text[start..].find("</think>") {
            Some(end) => text.replace_range(start..start + end + "</think>".len(), ""),
            None => text.truncate(start),
        }
    }
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Err(LlmError::InvalidOutput("输出里没有 JSON 对象".into()));
    };
    if end < start {
        return Err(LlmError::InvalidOutput("输出里没有 JSON 对象".into()));
    }
    let json = &text[start..=end];
    serde_json::from_str::<serde_json::Value>(json)
        .map_err(|e| LlmError::InvalidOutput(format!("JSON 无法解析：{e}")))?;
    Ok(json.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_json_strips_think_and_fences() {
        let raw = "<think>先想\n{\"x\":0}</think>\n```json\n{\"a\":[1,{\"b\":2}]}\n```\n";
        assert_eq!(extract_json(raw).unwrap(), r#"{"a":[1,{"b":2}]}"#);
    }

    #[test]
    fn unclosed_think_has_no_json() {
        let err = extract_json("<think>{\"a\":1}").unwrap_err();
        assert!(matches!(err, LlmError::InvalidOutput(_)));
    }

    fn req(max_tokens: u32) -> LlmJsonRequest {
        LlmJsonRequest {
            system: "s".into(),
            user: "u".into(),
            schema_name: "n".into(),
            schema_json: r#"{"type":"object"}"#.into(),
            max_tokens,
            temperature: 0.0,
            seed: None,
            quick: false,
        }
    }

    fn sent_max_tokens(cfg: &OpenAiConfig) -> u64 {
        let body = request_body(cfg, JsonMode::JsonSchema, &req(2048)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        v["max_tokens"].as_u64().unwrap()
    }

    /// 思考型模型的推理 token 也算进 max_tokens：没关思考时额外留出推理余量，关了就按原值。
    #[test]
    fn max_tokens_includes_reasoning_allowance() {
        let mut cfg = OpenAiConfig::new("http://x/v1", "m");
        assert_eq!(sent_max_tokens(&cfg), 2048 + u64::from(REASONING_ALLOWANCE));
        cfg.disable_thinking = true;
        assert_eq!(sent_max_tokens(&cfg), 2048);
    }

    #[test]
    fn truncated_output_is_invalid() {
        let text = r#"{"choices":[{"message":{"content":"{\"a\":"},"finish_reason":"length"}]}"#;
        assert!(matches!(
            parse_response(text),
            Err(LlmError::InvalidOutput(_))
        ));
    }
}
