// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目里的枚举和读接口返回的结构。枚举在库里存成英文字符串。

use std::path::PathBuf;

use aw_text::Lang;

use crate::ProjectError;

macro_rules! str_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => stringify!($variant)),+ }
            }

            pub fn parse(s: &str) -> Result<Self, ProjectError> {
                match s {
                    $(stringify!($variant) => Ok(Self::$variant),)+
                    other => Err(ProjectError::Corrupt(format!(
                        "未知的{}取值：{other}", stringify!($name)
                    ))),
                }
            }
        }
    };
}

str_enum!(
    /// 按卷章 / 直接按章。
    Structure { Volumes, Flat }
);
str_enum!(
    /// 句子类型。
    SegmentKind { Narration, Dialogue, Heading, Pause }
);
str_enum!(
    /// 句子渲染状态：Pending/Stale → Rendering → Ready | Failed。调度时 Stale 与 Pending 同等对待。
    SegmentStatus { Pending, Rendering, Ready, Failed, Stale }
);
str_enum!(
    /// 渲染任务（以章为单位）的状态。
    JobState { Queued, Done, Cancelled }
);
str_enum!(
    /// 正文 / 前置 / 后置。
    ChapterKind { Body, Front, Back }
);

impl From<aw_import::ChapterKind> for ChapterKind {
    fn from(k: aw_import::ChapterKind) -> Self {
        match k {
            aw_import::ChapterKind::Body => Self::Body,
            aw_import::ChapterKind::Front => Self::Front,
            aw_import::ChapterKind::Back => Self::Back,
        }
    }
}

/// 建项目选项。`language` 为空时用预览识别出的语言。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateOptions {
    pub structure: Structure,
    pub language: Option<Lang>,
}

/// 建项目进度：每章完成时回报一次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done_chapters: u32,
    pub total_chapters: u32,
    pub chars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub path: PathBuf,
    pub title: String,
    pub author: Option<String>,
    pub language: Lang,
    pub structure: Structure,
    pub volume_count: u32,
    pub chapter_count: u32,
    pub segment_count: u32,
    pub char_count: u64,
}

str_enum!(
    /// 选角任务状态：Idle → Running → Paused → PendingReview → Idle（设计 §3.4）。
    CastingState { Idle, Running, Paused, PendingReview }
);

/// 存成小写英文的枚举（与 LLM schema 的取值一致）。
macro_rules! lower_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $s),+ }
            }

            pub fn parse(s: &str) -> Result<Self, ProjectError> {
                match s {
                    $($s => Ok(Self::$variant),)+
                    other => Err(ProjectError::Invalid(format!(
                        "未知的{}取值：{other}", stringify!($name)
                    ))),
                }
            }
        }
    };
}

lower_enum!(
    /// 台词的情绪（设计 §4）。旁白固定 neutral。
    Emotion {
        Neutral => "neutral", Happy => "happy", Sad => "sad", Angry => "angry",
        Fearful => "fearful", Surprised => "surprised", Disgusted => "disgusted",
        Tender => "tender", Serious => "serious", Excited => "excited",
    }
);

impl Emotion {
    /// 界面显示的中文名。
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Neutral => "平静",
            Self::Happy => "开心",
            Self::Sad => "难过",
            Self::Angry => "生气",
            Self::Fearful => "害怕",
            Self::Surprised => "惊讶",
            Self::Disgusted => "厌恶",
            Self::Tender => "温柔",
            Self::Serious => "严肃",
            Self::Excited => "激动",
        }
    }
}

lower_enum!(
    /// 角色性别（AI 推断或用户指定）。
    Gender { Male => "male", Female => "female", Unknown => "unknown" }
);

lower_enum!(
    /// 角色年龄段。
    AgeGroup {
        Child => "child", Young => "young", Adult => "adult", Elder => "elder", Unknown => "unknown",
    }
);

impl AgeGroup {
    /// 年龄段的序号（分配声音时算距离用）；未知按成年。
    pub fn rank(self) -> u8 {
        match self {
            Self::Child => 0,
            Self::Young => 1,
            Self::Adult | Self::Unknown => 2,
            Self::Elder => 3,
        }
    }
}

/// 情绪强度分档（设计 §4）：< 0.4 “略带” = 0，0.4–0.7 默认 = 1，> 0.7 “非常” = 2。
/// 只有档位变化才影响合成（进缓存键），同档内的微调不重做。
pub fn intensity_tier(intensity: f32) -> u8 {
    if intensity < 0.4 {
        0
    } else if intensity <= 0.7 {
        1
    } else {
        2
    }
}
