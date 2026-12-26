// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Rust 核心对外的 UniFFI 导出层：推理回调、渲染器、批量渲染（过时）、导入会话、项目、
//! 选角任务与 LLM 引擎、云端 TTS（火山引擎）与费用。

mod assemble;
mod audio_errors;
mod book_mode;
mod cache;
mod casting;
mod casting_types;
mod characters;
mod cloud;
mod editing;
mod engine;
mod errors;
mod events;
mod export;
mod import;
mod llm;
mod mix;
pub use mix::{
    DialogueClip, MixClip, MixIssue, MixIssueKind, MixPosition, MixSettings, StemExport,
};
mod people;
mod preview;
mod project;
mod project_voice;
mod render;
mod render_query;
mod renderer;
mod stream;
mod stream_map;
mod stream_source;
mod voice_assignment;
mod voice_switch;

pub use assemble::{ChapterTimeline, SkippedSegment, StreamOptions, TimelineEntry};
pub use audio_errors::AudioError;
pub use book_mode::NarrationMode;
pub use cache::CacheUsage;
pub use casting::{
    ApplyCastingResult, CastingBatchMetrics, CastingDecision, CastingError, CastingEvent,
    CastingJobInfo, CastingJobState, CastingListener, CastingMetrics, CastingReview, CastingRisk,
    CastingRunner, CastingScope, LibraryVoice, MergeSuggestion, RecentLine, ReviewCharacter,
    VoiceAssignOptions, VoiceRole, assign_library_voices,
};
pub use casting_types::{
    AgeGroup, CharacterInfo, Emotion, Gender, VoiceEngineKind, VoiceInfo, emotion_label_zh,
    voice_catalog, voice_catalog_for, voice_supports_emotion,
};
pub use cloud::{
    CloudChargeInfo, CloudCostEstimate, CloudRenderMetrics, CloudRenderOptions, CloudSpendInfo,
    VOLC_DEFAULT_PRICE_MICRO_PER_10K, VolcTtsConfig, format_micro_yuan,
    volc_default_price_micro_yuan_per_10k_chars, volc_tts_engine,
};
pub use editing::{EditStatus, Performance, RangeAnchor, ReadingRule, SceneInfo, TextIdentity};
pub use engine::{EngineError, TtsAudio, TtsEngine, TtsRequest};
pub use errors::{ImportError, ProjectError};
pub use events::{CoreEvent, CoreEventListener};
pub use export::{
    AacEncoderSetup, AacFrameEncoder, EncoderError, ExportChannels, ExportCoverChoice, ExportError,
    ExportFileKind, ExportListener, ExportMetadata, ExportOptions, ExportPhase, ExportProgress,
    ExportSampleRate, ExportSettings, ExportSplit, ExportedChapter, ExportedFile, LoudnessPreset,
    UnreadySegment, export_book,
};
pub use import::{
    ChapterKind, ImportNodeKind, ImportPreview, ImportProgressListener, ImportSession, PdfMeta,
    PdfOutlineEntry, PreviewNode, SourceFormat,
};
pub use llm::{
    LlmEngine, LlmError, LlmJsonRequest, OpenAiCompatConfig, SecretStore, openai_compatible_engine,
};
pub use people::{CastingDossier, CastingPerson, MergedPerson, PersonHint, PersonRename};
pub use preview::PreviewChapter;
pub use project::{
    ChapterInfo, LexiconEntry, Project, ProjectCreateOptions, ProjectStructure, ProjectSummary,
    SegmentInfo, SegmentKind, SegmentStatus, VolumeInfo,
};
pub use render::{CancelToken, RenderError, RenderItem, RenderResult, render_batch};
pub use render_query::{JobState, QueuePage, QueuedChapter, RenderManifest, RenderStatus};
pub use renderer::{CacheGcStats, Renderer, RendererConfig, RendererError};
pub use spoken::{SegmentVoice, SpokenEdit};
pub use stream::{AudioBlock, BlockState, ChapterStream};
pub use voice_assignment::{
    VoiceAssignmentConflict, VoiceAssignmentPlan, VoiceAssignmentPlans, VoiceAssignmentRole,
};
pub use voice_switch::{
    SettingsStep, VoiceSwitch, VoiceSwitchAssignment, VoiceSwitchOutcome, VoiceSwitchPlan,
    VoiceSwitchTicket,
};

uniffi::setup_scaffolding!("awcore");

mod share;
mod spoken;
