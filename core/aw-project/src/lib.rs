// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! `.awproj` 项目包：SQLite 表结构、建项目、打开、按章分页读句子、改文字和词典。

mod create;
mod error;
mod lexicon;
mod model;
mod project;
mod read;
mod schema;
mod segments;
mod write;

pub use create::{NARRATOR, create_project};
pub use error::ProjectError;
pub use lexicon::LexiconEntry;
pub use model::{
    ChapterKind, CreateOptions, Progress, ProjectSummary, SegmentKind, SegmentStatus, Structure,
};
pub use project::Project;
pub use read::{BookInfo, ChapterInfo, SegmentInfo, VolumeInfo};
pub use schema::SCHEMA_VERSION;
