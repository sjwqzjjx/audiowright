// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染调度与缓存。

mod cache;
mod instruct;
mod key;

pub use instruct::{DEFAULT_INTENSITY, emotion_instruct};

pub use cache::{AudioCache, CacheUsage, GcStats};
pub use key::{
    KEY_VERSION, VOICE_VERSION, engine_language, render_key, resolve_voice, segment_seed,
};
mod control;
mod engine;
mod events;
mod lock;
mod outcome;
mod progress;
mod renderer;
mod scheduler;

pub use engine::{Synth, SynthAudio, SynthError, SynthRequest};
pub use events::{RenderEvent, RenderListener};
pub use lock::LOCK_FILE;
pub use renderer::{RenderError, Renderer, RendererConfig};
