// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角相关的枚举与记录（情绪、性别、年龄段、角色、声音目录）。

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Emotion {
    Neutral,
    Happy,
    Sad,
    Angry,
    Fearful,
    Surprised,
    Disgusted,
    Tender,
    Serious,
    Excited,
}

macro_rules! mirror {
    ($ffi:ident, $core:path, [$($v:ident),+]) => {
        impl From<$core> for $ffi {
            fn from(v: $core) -> Self {
                use $core as C;
                match v { $(C::$v => Self::$v),+ }
            }
        }
        impl From<$ffi> for $core {
            fn from(v: $ffi) -> Self {
                use $core as C;
                match v { $($ffi::$v => C::$v),+ }
            }
        }
    };
}

mirror!(
    Emotion,
    aw_project::Emotion,
    [
        Neutral, Happy, Sad, Angry, Fearful, Surprised, Disgusted, Tender, Serious, Excited
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Gender {
    Male,
    Female,
    Unknown,
}

mirror!(Gender, aw_project::Gender, [Male, Female, Unknown]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgeGroup {
    Child,
    Young,
    Adult,
    Elder,
    Unknown,
}

mirror!(
    AgeGroup,
    aw_project::AgeGroup,
    [Child, Young, Adult, Elder, Unknown]
);

/// 情绪的中文名（界面显示）。
#[uniffi::export]
pub fn emotion_label_zh(emotion: Emotion) -> String {
    aw_project::Emotion::from(emotion).label_zh().to_string()
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CharacterInfo {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub is_narrator: bool,
    pub voice_id: Option<String>,
    pub line_count: u32,
    /// AI 判给它的台词的平均置信度（0–1）；没有台词为 nil。
    pub avg_confidence: Option<f32>,
}

impl From<aw_project::CharacterInfo> for CharacterInfo {
    fn from(c: aw_project::CharacterInfo) -> Self {
        Self {
            id: c.id,
            name: c.name,
            aliases: c.aliases,
            gender: c.gender.into(),
            age: c.age.into(),
            description: c.description,
            is_narrator: c.is_narrator,
            voice_id: c.voice_id,
            line_count: c.line_count,
            avg_confidence: c.avg_confidence,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VoiceEngineKind {
    Local,
    Volc,
}

/// 可选的声音。`languages` 第一个是母语。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceInfo {
    pub id: String,
    pub engine: VoiceEngineKind,
    pub display_name: String,
    pub gender: Gender,
    pub age: AgeGroup,
    pub languages: Vec<String>,
    pub style: String,
    /// 能不能按情绪合成：不能时界面把情绪控件置灰，渲染也不传情绪。
    pub supports_emotion: bool,
}

fn to_ffi(v: &aw_casting::VoiceInfo) -> VoiceInfo {
    VoiceInfo {
        id: v.id.to_string(),
        engine: match v.engine {
            aw_casting::VoiceEngineKind::Local => VoiceEngineKind::Local,
            aw_casting::VoiceEngineKind::Volc => VoiceEngineKind::Volc,
        },
        display_name: v.display_name.to_string(),
        gender: v.gender.into(),
        age: v.age.into(),
        languages: v.languages.iter().map(|s| s.to_string()).collect(),
        style: v.style.to_string(),
        supports_emotion: v.supports_emotion,
    }
}

/// 完整声音目录：Qwen3-TTS 内置音色在前，火山引擎音色（`volc:` 前缀，未经真实接口验证）在后。
/// 给自动分配和按 id 查名字用；**界面上的声音下拉列表请用 `voice_catalog_for(local_only)`**，
/// 否则“只用本机”时也会列出火山音色。
#[uniffi::export]
pub fn voice_catalog() -> Vec<VoiceInfo> {
    aw_casting::voice_catalog().iter().map(to_ffi).collect()
}

/// 列表用的声音目录：`local_only`（“只用本机”）为真时不含火山音色。
#[uniffi::export]
pub fn voice_catalog_for(local_only: bool) -> Vec<VoiceInfo> {
    aw_casting::catalog_for(local_only)
        .iter()
        .map(to_ffi)
        .collect()
}

/// 声音能不能按情绪合成（设计 §11-8）：目录里的按目录；不在目录里的本机声音当作能，其余不能。
#[uniffi::export]
pub fn voice_supports_emotion(voice_id: String) -> bool {
    aw_casting::voice_supports_emotion(&voice_id)
}
