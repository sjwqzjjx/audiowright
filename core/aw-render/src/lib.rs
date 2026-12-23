// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染调度与缓存。

mod cache;
mod instruct;
mod key;

pub use instruct::{DEFAULT_INTENSITY, emotion_instruct};

pub use cache::{AudioCache, CacheUsage, GcStats};
pub use key::{
    EngineKind, KEY_VERSION, KeyParts, VOICE_VERSION, VOLC_PREFIX, VoiceSources, engine_for_voice,
    engine_language, render_key, resolve_segment_voice, segment_seed,
};
mod control;
mod engine;
mod events;
mod lock;
mod outcome;
mod prepare;
mod progress;
mod recheck;
mod renderer;
mod routing;
mod scheduler;
mod spend;
mod stall;
mod throttle;

pub use engine::{Synth, SynthAudio, SynthError, SynthRequest};
pub use events::{CloudPauseReason, RenderEvent, RenderListener};
pub use lock::LOCK_FILE;
pub use renderer::{RenderError, Renderer, RendererConfig};
pub use routing::{
    CloudEstimate, CloudOptions, DEFAULT_CLOUD_CONCURRENCY, EstimateOptions, SegmentVoice,
    billable_chars, cloud_cost_micro, estimate_cloud_cost, segment_voice,
};
pub use spend::{CloudMetrics, format_yuan};
pub use stall::{StallPolicy, stall_threshold};
pub use throttle::RateLimitPolicy;
