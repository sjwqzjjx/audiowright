// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 自动选角（设计 §3）：规则预标注 → LLM 两步约束 → 合并角色表 → 后台任务 → 审核应用 →
//! 自动分配声音；另有人工修正的辅助函数和评测。

mod line;
mod rules;

pub use line::{Line, LineKind, lines_from_segments};
pub use rules::{HintSource, RuleHint, rule_hints};

mod batch;
mod prompt;
mod roster;
mod schema;

pub use batch::{Batch, make_batches};
pub use prompt::{lines_prompt, render_batch, roster_prompt, unknown_speaker};
pub use roster::{Roster, RosterEntry, normalize_name};
pub use schema::{Verdict, lines_schema, parse_lines, parse_roster, roster_schema};

mod retelling;
mod step;

pub use step::{BatchOutcome, LineCast, MAX_KNOWN_CHARACTERS, StepError, cast_batch};

pub mod eval;

mod job;
mod lock;

pub use job::{
    CastingConfig, CastingError, CastingEvent, CastingListener, CastingReview, CastingRunner,
    CastingScope, RecentLine, ReviewCharacter, job_status, review,
};
pub use lock::CASTING_LOCK_FILE;

mod voices;

pub use voices::{
    AssignContext, MINOR_LINE_COUNT, VoiceEngineKind, VoiceInfo, assign_voices, builtin_voices,
    catalog_for, voice_catalog, voice_supports_emotion, volc_supports_emotion, volc_voices,
};

mod apply;

pub use apply::{
    ReviewDecision, apply_review, discard_casting, same_rule_pattern_segments,
    segment_rule_candidate,
};
