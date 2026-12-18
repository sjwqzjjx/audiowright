// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 缓存键、每句种子、声音选择、引擎语言名。

/// 缓存键算法版本。改了键的组成就加 1，旧缓存自然失效。
pub const KEY_VERSION: u32 = 2;
/// M1 的声音没有版本概念，固定为 1。
pub const VOICE_VERSION: u32 = 1;

/// 每个字段前写 8 字节小端长度，避免 ("ab","c") 与 ("a","bc") 撞键。
fn field(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

/// `blake3(KEY_VERSION ‖ text_spoken ‖ voice_id ‖ voice_version ‖ language ‖ seed ‖ model_profile)`
/// 的十六进制。`model_profile` 是 App 按推理设置算出的首选模型档位（不是服务实际用的模型：
/// 服务因内存回退时实际模型调用前不知道，存在句子的 model_id 上）。档位变了键就变，
/// 换档后过时的句子不会命中旧档位的缓存。
pub fn render_key(
    text_spoken: &str,
    voice_id: &str,
    voice_version: u32,
    language: &str,
    seed: u64,
    model_profile: &str,
) -> String {
    let mut h = blake3::Hasher::new();
    field(&mut h, &KEY_VERSION.to_le_bytes());
    field(&mut h, text_spoken.as_bytes());
    field(&mut h, voice_id.as_bytes());
    field(&mut h, &voice_version.to_le_bytes());
    field(&mut h, language.as_bytes());
    field(&mut h, &seed.to_le_bytes());
    field(&mut h, model_profile.as_bytes());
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

/// 声音选择顺序：单句覆盖 → 角色 → 书默认 → 渲染器配置。空字符串视为未设置。
pub fn resolve_voice(
    segment: Option<&str>,
    character: Option<&str>,
    book: Option<&str>,
    fallback: &str,
) -> String {
    [segment, character, book]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// 句子语言代码 → 推理服务的语言名（服务按模型 config 的小写语言名校验）。
pub fn engine_language(code: &str) -> Option<&'static str> {
    match code {
        "zh" => Some("chinese"),
        "en" => Some("english"),
        _ => None,
    }
}
