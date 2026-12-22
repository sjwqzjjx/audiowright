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

/// 服务端可能回显正文和凭据，只做分类，不拼接到错误、日志或项目里。
pub(super) fn classify(status: u16, text: &str, voice: &str) -> Outcome {
    let body: Body = serde_json::from_str(text).unwrap_or_default();
    let lower = body.message.unwrap_or_default().to_ascii_lowercase();
    let code = body.code.unwrap_or(0);
    if status == 401 || status == 403 || lower.contains("grant not found") {
        return Outcome::Fatal(VolcError::Auth(
            "火山引擎拒绝了凭据，请检查 appid 和 access token".into(),
        ));
    }
    if lower.contains("access denied") {
        return Outcome::Fatal(VolcError::Auth(
            "没有这个音色的使用授权，请先在火山引擎控制台开通".into(),
        ));
    }
    if (300..400).contains(&status) {
        return Outcome::Fatal(VolcError::Unavailable(
            "接口返回重定向，请核对最终接口地址".into(),
        ));
    }
    if code == CODE_OK {
        return match (status, body.data.as_deref()) {
            (200..=299, Some(data)) => match decode_pcm(data) {
                Ok(audio) => Outcome::Audio(audio),
                Err(e) => Outcome::Fatal(e),
            },
            _ => Outcome::Fatal(VolcError::BillingUnknown("未获得完整音频".into())),
        };
    }
    if status == 429 || code == CODE_CONCURRENCY {
        return Outcome::Fatal(VolcError::RateLimited { retry_after: None });
    }
    Outcome::Fatal(match code {
        CODE_TEXT_TOO_LONG => VolcError::TextTooLong("火山引擎认为这句太长".into()),
        CODE_INVALID_TEXT => VolcError::InvalidText("火山引擎不接受这句文本".into()),
        CODE_VOICE_NOT_FOUND => VolcError::VoiceNotFound(voice.to_string()),
        _ if lower.contains("init engine instance failed") || lower.contains("voice_type") => {
            VolcError::VoiceNotFound(voice.to_string())
        }
        // 处理超时或响应不完整时，无法断定服务没有完成合成。
        3030 | 3031 | 3032 | 3040 => VolcError::BillingUnknown("服务处理结果未知".into()),
        _ if matches!(status, 408 | 504) => VolcError::BillingUnknown("服务超时".into()),
        _ if status >= 500 || code == 3005 => {
            return Outcome::Retry(VolcError::Unavailable(format!(
                "火山引擎服务暂时不可用（HTTP {status}）"
            )));
        }
        _ if status == 413 => VolcError::TextTooLong("火山引擎拒收过长请求".into()),
        _ if status < 300 && code == 0 => VolcError::BillingUnknown("服务响应无法解析".into()),
        _ => VolcError::Other(format!("火山引擎拒绝了请求（HTTP {status}，code {code}）")),
    })
}

/// base64 → 16 bit 小端 PCM → [-1, 1] 的 f32。
fn decode_pcm(data: &str) -> Result<VolcAudio, VolcError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|_| VolcError::BillingUnknown("火山引擎返回的音频不是合法的 base64".into()))?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return Err(VolcError::BillingUnknown("音频数据不完整".into()));
    }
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
