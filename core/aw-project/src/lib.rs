// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! `.awproj` 项目包：SQLite 表结构、建项目、打开、按章分页读句子、改文字和词典。

mod billing;
mod book_mode;
mod book_settings;
mod book_voice;
mod casting_apply;
mod casting_drafts;
mod casting_invalidate;
mod casting_progress;
mod casting_store;
mod character_identity;
mod characters;
mod cloud;
mod create;
mod error;
mod history;
mod lexicon;
mod refine;
mod scenes;
#[doc(hidden)]
pub use history::override_history_byte_limit;
pub use history::{EditStatus, SettingsStep, TextIdentity};
pub use refine::{Performance, ReadingRule};
pub use scenes::{Anchor, Scene};
mod mix;
mod model;
mod people;
pub use mix::{MixAnchor, MixRow};
mod preview;
mod project;
mod queue_page;
mod read;
mod ready_check;
mod render_manifest;
mod render_query;
mod render_state;
mod schema;
mod segments;
mod spoken;
mod voice_switch;
mod write;

pub use billing::{CloudOutcome, PendingCloudCharge};
pub use book_mode::NarrationMode;
pub use casting_apply::{
    ApplyPlan, ApplyStats, AssignVoices, PlanCharacter, PlanLine, VoiceCandidate,
};
pub use casting_store::{BatchTarget, CastingJobRow, DraftCharacter, DraftLine, ENGINE_SEPARATOR};
pub use characters::CharacterInfo;
pub use cloud::{CloudSpend, VoiceRow};
pub use create::{NARRATOR, create_project};
pub use error::ProjectError;
pub use lexicon::LexiconEntry;
pub use model::{
    AgeGroup, CastingState, ChapterKind, CreateOptions, Emotion, Gender, JobState, Progress,
    ProjectSummary, SegmentKind, SegmentStatus, Structure, intensity_tier,
};
pub use people::{DossierUpdate, Person, PersonHint, PersonKind, PersonLocal, PersonSource};
pub use preview::PreviewChapter;
pub use project::Project;
pub use queue_page::QueuePage;
pub use read::{BookInfo, ChapterInfo, SegmentInfo, VolumeInfo};
pub use render_manifest::{RenderManifest, clone_profile_for, is_clone_profile};
pub use render_query::{
    AUDIO_CACHE_DIR, AssemblyDigest, AssemblySegment, ChapterProgress, QueuedChapter, RenderStatus,
    aggregate_scans, cache_file,
};
pub use render_state::{CLOUD_PROFILE_VOLC, ReadyInfo, RenderCandidate};
pub use schema::SCHEMA_VERSION;
pub use voice_switch::{SwitchOutcome, VoiceSwitch, VoiceSwitchPlan};

mod share;
