// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 火山引擎请求体、响应解析、错误分类、情绪映射。**未经真实接口验证**：按公开的
//! “豆包语音合成 HTTP 非流式接口”文档实现，等有凭据后补冒烟测试。

use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;

use super::{VolcAudio, VolcConfig, VolcError, VolcRequest};

/// 成功的业务码。
const CODE_OK: i64 = 3000;
/// 并发超限。
const CODE_CONCURRENCY: i64 = 3003;
/// 文本超长。
const CODE_TEXT_TOO_LONG: i64 = 3010;
/// 无效文本（空、只有标点、与语种不符）。
const CODE_INVALID_TEXT: i64 = 3011;
/// 音色查询失败。
const CODE_VOICE_NOT_FOUND: i64 = 3050;
/// 服务忙、处理超时 / 出错、等待超时、克隆链路异常：可以重试。
const RETRYABLE_CODES: &[i64] = &[3005, 3030, 3031, 3032, 3040];
/// 错误信息里最多附这么多字的服务端说明。
const SNIPPET_CHARS: usize = 120;

pub(super) fn request_body(
    cfg: &VolcConfig,
    app_id: &str,
    token: &str,
    reqid: &str,
    req: &VolcRequest,
) -> String {
    let mut audio = json!({
        "voice_type": req.voice_type,
        "encoding": "pcm",
        "rate": super::VOLC_SAMPLE_RATE,
        "speed_ratio": req.speed_ratio,
    });
    if let Some(emotion) = &req.emotion {
        audio["emotion"] = json!(emotion);
        audio["enable_emotion"] = json!(true);
        if let Some(scale) = req.emotion_scale {
            audio["emotion_scale"] = json!(scale);
        }
    }
    json!({
        "app": { "appid": app_id, "token": token, "cluster": cfg.cluster },
        "user": { "uid": cfg.uid },
        "audio": audio,
        "request": {
            "reqid": reqid,
            "text": req.text,
            "text_type": "plain",
            "operation": "query",
        },
    })
    .to_string()
}

#[derive(Deserialize, Default)]
struct Body {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    data: Option<String>,
}

/// 一次往返的结果分类。
pub(super) enum Outcome {
    Audio(VolcAudio),
    Retry(VolcError),
    Fatal(VolcError),
}

/// 服务端说明里去掉凭据（以防服务端回显），再截短：先截再替换会漏出跨过截断处的凭据前缀。
fn snippet(message: &str, secrets: &[&str]) -> String {
    let mut s = message.to_string();
    for secret in secrets.iter().filter(|x| !x.is_empty()) {
        s = s.replace(secret, "***");
    }
    s.chars().take(SNIPPET_CHARS).collect()
}

pub(super) fn classify(status: u16, text: &str, voice: &str, secrets: &[&str]) -> Outcome {
    let body: Body = serde_json::from_str(text).unwrap_or_default();
    let message = snippet(body.message.as_deref().unwrap_or(""), secrets);
    let lower = message.to_lowercase();
    let code = body.code.unwrap_or(0);
    if (200..300).contains(&status) && code == CODE_OK {
        return match body.data.as_deref().map(decode_pcm) {
            Some(Ok(audio)) => Outcome::Audio(audio),
            Some(Err(e)) => Outcome::Fatal(e),
            None => Outcome::Fatal(VolcError::Other("火山引擎没有返回音频".into())),
        };
    }
    if status == 401 || status == 403 || lower.contains("grant not found") {
        return Outcome::Fatal(VolcError::Auth(
            "火山引擎拒绝了凭据，请检查 appid 和 access token".into(),
        ));
    }
    if lower.contains("access denied") {
        return Outcome::Fatal(VolcError::Auth(format!(
            "没有音色 {voice} 的使用授权，请先在火山引擎控制台开通"
        )));
    }
    if status == 429 || code == CODE_CONCURRENCY {
        return Outcome::Retry(VolcError::RateLimited);
    }
    if status >= 500 || RETRYABLE_CODES.contains(&code) {
        return Outcome::Retry(VolcError::Unavailable(format!(
            "火山引擎服务暂时不可用（HTTP {status}，code {code}）"
        )));
    }
    Outcome::Fatal(match code {
        CODE_TEXT_TOO_LONG => VolcError::TextTooLong("火山引擎认为这句太长".into()),
        CODE_INVALID_TEXT => VolcError::InvalidText(format!("火山引擎不接受这句文本：{message}")),
        CODE_VOICE_NOT_FOUND => VolcError::VoiceNotFound(voice.to_string()),
        _ if lower.contains("init engine instance failed") || lower.contains("voice_type") => {
            VolcError::VoiceNotFound(voice.to_string())
        }
        _ => VolcError::Other(format!(
            "火山引擎拒绝了请求（HTTP {status}，code {code}）：{message}"
        )),
    })
}

/// base64 → 16 bit 小端 PCM → [-1, 1] 的 f32。
fn decode_pcm(data: &str) -> Result<VolcAudio, VolcError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|_| VolcError::Other("火山引擎返回的音频不是合法的 base64".into()))?;
    let samples = bytes
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    Ok(VolcAudio {
        sample_rate: super::VOLC_SAMPLE_RATE,
        samples,
    })
}

/// 我们的情绪名（`aw_project::Emotion::as_str`）→ 火山 `emotion` 参数。neutral 与未知返回 None。
/// 取值按公开的多情感音色说明整理，未经真实接口验证；音色不支持时服务端应忽略。
pub fn volc_emotion(emotion: &str) -> Option<&'static str> {
    Some(match emotion {
        "happy" => "happy",
        "sad" => "sad",
        "angry" => "angry",
        "fearful" => "scare",
        "surprised" => "surprise",
        "disgusted" => "hate",
        "tender" => "comfort",
        "serious" => "serious",
        "excited" => "energetic",
        _ => return None,
    })
}

/// 强度档位（`aw_project::intensity_tier`：0 略带 / 1 默认 / 2 非常）→ 火山 `emotion_scale`（1–5）。
pub fn volc_emotion_scale(tier: u8) -> u8 {
    match tier {
        0 => 2,
        1 => 4,
        _ => 5,
    }
}
