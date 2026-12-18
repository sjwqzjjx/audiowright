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
