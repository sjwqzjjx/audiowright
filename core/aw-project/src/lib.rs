// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! `.awproj` 项目包：SQLite 表结构、建项目、打开、按章分页读句子、改文字和词典。

mod book_mode;
mod book_settings;
mod book_voice;
mod casting_apply;
mod casting_store;
mod characters;
mod cloud;
mod create;
mod error;
mod lexicon;
mod model;
mod preview;
mod project;
mod read;
mod render_query;
mod render_state;
mod schema;
mod segments;
mod write;

pub use book_mode::NarrationMode;
pub use casting_apply::{
    ApplyPlan, ApplyStats, AssignVoices, PlanCharacter, PlanLine, VoiceCandidate,
};
pub use casting_store::{CastingJobRow, DraftCharacter, DraftLine};
pub use characters::CharacterInfo;
pub use cloud::{CloudSpend, VoiceRow};
pub use create::{NARRATOR, create_project};
pub use error::ProjectError;
pub use lexicon::LexiconEntry;
pub use model::{
    AgeGroup, CastingState, ChapterKind, CreateOptions, Emotion, Gender, JobState, Progress,
    ProjectSummary, SegmentKind, SegmentStatus, Structure, intensity_tier,
};
pub use preview::PreviewChapter;
pub use project::Project;
pub use read::{BookInfo, ChapterInfo, SegmentInfo, VolumeInfo};
pub use render_query::{
    AUDIO_CACHE_DIR, AssemblyDigest, AssemblySegment, ChapterProgress, QueuedChapter, RenderStatus,
    aggregate_scans, cache_file,
};
pub use render_state::{CLOUD_PROFILE_VOLC, ReadyInfo, RenderCandidate};
pub use schema::SCHEMA_VERSION;
