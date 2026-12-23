// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 缓存键、每句种子、声音选择、引擎判定、引擎语言名。

/// 缓存键算法版本。改了键的组成就加 1，旧缓存自然失效。
/// v4：本机使用含快照的模型版本与声音修订，回落产物单独寻址。
pub const KEY_VERSION: u32 = 4;
/// 云端没有本机档位，沿用 v3 的实际服务参数，保留已付费缓存与未决账单的同键保护。
pub(crate) const LEGACY_KEY_VERSION: u32 = 3;
/// 预设音色的初始修订。
pub const VOICE_VERSION: u32 = 1;

/// 声音 id 前缀：火山引擎（豆包语音）的声音。
pub const VOLC_PREFIX: &str = "volc:";

/// 合成引擎：本机（Swift 推理服务）或火山引擎。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EngineKind {
    Local,
    Volc,
}

impl EngineKind {
    /// 进缓存键的名字。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Volc => "volc",
        }
    }
}

/// 按声音 id 前缀选引擎：`volc:` → 火山，其余（`qwen3:` 和未知前缀）→ 本机，
/// 未知前缀由本机引擎自己报“不支持的声音”（与 M1 一致）。
pub fn engine_for_voice(voice_id: &str) -> EngineKind {
    if voice_id.starts_with(VOLC_PREFIX) {
        EngineKind::Volc
    } else {
        EngineKind::Local
    }
}

/// 每个字段前写 8 字节小端长度，避免 ("ab","c") 与 ("a","bc") 撞键。
fn field(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

/// 缓存键的组成。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyParts<'a> {
    pub text_spoken: &'a str,
    pub voice_id: &'a str,
    pub voice_version: u32,
    pub language: &'a str,
    pub seed: u64,
    /// 首选档位，格式为 ModelID.rawValue 或 ModelID.rawValue@快照。云端句固定为云端档位。
    pub model_profile: &'a str,
    /// 合成风格：本机 = 情绪指令文本（由 emotion + 强度档位决定，同档内强度变化不变），
    /// 云端 = 服务商的情绪参数；None = 不带情绪。
    pub style: Option<&'a str>,
    pub engine: EngineKind,
}

/// `blake3(KEY_VERSION ‖ text ‖ voice ‖ voice_version ‖ language ‖ seed ‖ profile ‖ style ‖ engine)`
/// 的十六进制。style 先写一个“有没有”标记，None 与空串不同键。
pub fn render_key(p: &KeyParts<'_>) -> String {
    versioned_key(p, key_version(p.engine))
}

pub(crate) fn key_version(engine: EngineKind) -> u32 {
    match engine {
        EngineKind::Local => KEY_VERSION,
        EngineKind::Volc => LEGACY_KEY_VERSION,
    }
}

pub(crate) fn versioned_key(p: &KeyParts<'_>, version: u32) -> String {
    let mut h = blake3::Hasher::new();
    field(&mut h, &version.to_le_bytes());
    field(&mut h, p.text_spoken.as_bytes());
    field(&mut h, p.voice_id.as_bytes());
    field(&mut h, &p.voice_version.to_le_bytes());
    field(&mut h, p.language.as_bytes());
    field(&mut h, &p.seed.to_le_bytes());
    field(&mut h, p.model_profile.as_bytes());
    match p.style {
        Some(style) => {
            field(&mut h, &[1]);
            field(&mut h, style.as_bytes());
        }
        None => field(&mut h, &[0]),
    }
    field(&mut h, p.engine.as_str().as_bytes());
    h.finalize().to_hex().to_string()
}

/// `u64(blake3(book_seed ‖ text_spoken ‖ nonce)[0..8])`（小端）。同一句每次结果一样，“换一版”时 nonce + 1。
pub fn segment_seed(book_seed: u64, text_spoken: &str, nonce: u32) -> u64 {
    let mut h = blake3::Hasher::new();
    field(&mut h, &book_seed.to_le_bytes());
    field(&mut h, text_spoken.as_bytes());
    field(&mut h, &nonce.to_le_bytes());
    let bytes = h.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&bytes.as_bytes()[..8]);
    u64::from_le_bytes(first)
}

/// 一句的声音来源。空字符串一律视为未设置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceSources<'a> {
    /// 单句换声音。
    pub segment_override: Option<&'a str>,
    /// 说话人角色的声音。
    pub character: Option<&'a str>,
    /// 说话人是旁白（或没有说话人）。
    pub is_narrator: bool,
    /// 书的默认声音。
    pub book: Option<&'a str>,
    /// 渲染器配置的默认声音。
    pub fallback: &'a str,
}

/// 设计 §4：`voice_override ?? character.voice_id ?? book.default_voice_id`，旁白句用书的默认声音
/// （旁白角色自己的声音只在书没设默认声音时兜底），都没有时用渲染器配置。
pub fn resolve_segment_voice<'a>(s: &VoiceSources<'a>) -> String {
    let set = |v: Option<&'a str>| v.filter(|v| !v.trim().is_empty());
    let order: [Option<&str>; 3] = if s.is_narrator {
        [set(s.segment_override), set(s.book), set(s.character)]
    } else {
        [set(s.segment_override), set(s.character), set(s.book)]
    };
    order
        .into_iter()
        .flatten()
        .next()
        .unwrap_or(s.fallback)
        .trim()
        .to_string()
}

/// 全书层面决定声音的设置。调度、费用估算和单句查询共用，保证说的和做的一致。
#[derive(Debug, Clone, Copy)]
pub(crate) struct BookVoices<'a> {
    /// 单人模式：全书按旁白处理，只有单句换声音仍然有效。
    pub single: bool,
    pub book: Option<&'a str>,
    pub fallback: &'a str,
}

impl BookVoices<'_> {
    pub fn route(
        &self,
        segment_override: Option<&str>,
        character: Option<&str>,
        is_narrator: bool,
    ) -> (String, EngineKind) {
        let voice = resolve_segment_voice(&VoiceSources {
            segment_override,
            character: character.filter(|_| !self.single),
            is_narrator: self.single || is_narrator,
            book: self.book,
            fallback: self.fallback,
        });
        let kind = engine_for_voice(&voice);
        (voice, kind)
    }
}

/// 句子语言代码 → 推理服务的语言名（服务按模型 config 的小写语言名校验）。
pub fn engine_language(code: &str) -> Option<&'static str> {
    match code {
        "zh" => Some("chinese"),
        "en" => Some("english"),
        _ => None,
    }
}

/// 请求键已经包含目标档位和快照。回落文件永不写到目标键下，也不覆盖别的回落版本。
pub(crate) fn artifact_key(request: String, profile: &str, actual: &str) -> String {
    if profile == actual || profile == aw_project::CLOUD_PROFILE_VOLC {
        return request;
    }
    let mut h = blake3::Hasher::new();
    field(&mut h, b"aw-render/actual-model");
    field(&mut h, request.as_bytes());
    field(&mut h, actual.as_bytes());
    h.finalize().to_hex().to_string()
}

/// 克隆声音只能使用完整的版本标识。指纹由声音库对参考音和复核稿一起计算。
pub(crate) fn voice_identity(voice: &str) -> Option<(u32, Option<&str>)> {
    let Some(clone) = voice.strip_prefix("clone:") else {
        return Some((VOICE_VERSION, None));
    };
    let (uuid, rest) = clone.split_once(':')?;
    let (revision, fingerprint) = rest.split_once(':')?;
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
        || fingerprint.len() != 64
        || !fingerprint
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || !revision.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let revision = revision.parse().ok()?;
    Some((revision, Some(fingerprint)))
}
