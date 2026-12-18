// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Rust 核心对外的 UniFFI 导出层：推理回调、渲染器、批量渲染（过时）、导入会话和项目。

mod engine;
mod errors;
mod events;
mod import;
mod project;
mod project_voice;
mod render;
mod render_query;
mod renderer;

pub use engine::{EngineError, TtsAudio, TtsEngine, TtsRequest};
pub use errors::{ImportError, ProjectError};
pub use events::{CoreEvent, CoreEventListener};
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

uniffi::setup_scaffolding!("awcore");
