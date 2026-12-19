// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Rust 核心对外的 UniFFI 导出层：推理回调、渲染器、批量渲染（过时）、导入会话和项目。

mod assemble;
mod audio_errors;
mod cache;
mod engine;
mod errors;
mod events;
mod export;
mod import;
mod project;
mod project_voice;
mod render;
mod render_query;
mod renderer;
mod stream;
mod stream_map;
mod stream_source;

pub use assemble::{ChapterTimeline, SkippedSegment, StreamOptions, TimelineEntry};
pub use audio_errors::AudioError;
pub use cache::CacheUsage;
pub use engine::{EngineError, TtsAudio, TtsEngine, TtsRequest};
pub use errors::{ImportError, ProjectError};
pub use events::{CoreEvent, CoreEventListener};
pub use export::{
    AacEncoderSetup, AacFrameEncoder, EncoderError, ExportError, ExportFileKind, ExportListener,
    ExportOptions, ExportPhase, ExportProgress, ExportSplit, ExportedChapter, ExportedFile,
    UnreadySegment, export_book,
};
pub use import::{
    ChapterKind, ImportNodeKind, ImportPreview, ImportProgressListener, ImportSession, PreviewNode,
    SourceFormat,
};
pub use project::{
    ChapterInfo, LexiconEntry, Project, ProjectCreateOptions, ProjectStructure, ProjectSummary,
    SegmentInfo, SegmentKind, SegmentStatus, VolumeInfo,
};
pub use render::{CancelToken, RenderError, RenderItem, RenderResult, render_batch};
pub use render_query::{JobState, QueuedChapter, RenderStatus};
pub use renderer::{CacheGcStats, Renderer, RendererConfig, RendererError};
pub use stream::{AudioBlock, BlockState, ChapterStream};

uniffi::setup_scaffolding!("awcore");
