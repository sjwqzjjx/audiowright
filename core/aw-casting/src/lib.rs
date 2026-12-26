// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 自动选角（设计 §3）：规则预标注 → LLM 两步约束 → 合并角色表 → 后台任务 → 审核应用 →
//! 自动分配声音；另有人工修正的辅助函数和评测。

mod line;
mod rules;

pub use line::{Line, LineKind, SpeakerNote, lines_from_segments};
pub use rules::{HintSource, RuleHint, rule_hints};

mod batch;
mod prepare;
mod prompt;
mod roster;
mod schema;

pub use batch::{Batch, make_batches, starts_scene};
pub use prepare::prepare_batch;
pub use prompt::{lines_prompt, render_batch, roster_prompt, unknown_speaker};
pub use roster::{Roster, RosterEntry, display_name, normalize_name};
pub use schema::{Verdict, lines_schema, parse_lines, parse_roster, roster_schema};

mod library_voices;

pub use library_voices::{LibraryVoice, assign_library_voices};

mod retelling;
mod scene;
mod step;

pub use step::{
    BatchOutcome, LineCast, MAX_KNOWN_CHARACTERS, StepError, cast_batch, cast_prepared,
};

pub mod eval;

mod dossier;
mod job;
mod lock;

pub use dossier::edit::{
    DossierView, HintView, PersonRename, PersonView, dismiss_person_hint, dossier, mark_person,
    merge_people, rename_person, set_person_traits, settle_people, split_person,
};

pub use job::{
    BatchMetrics, CastingConfig, CastingError, CastingEvent, CastingListener, CastingReview,
    CastingRunner, CastingScope, RecentLine, ReviewCharacter, ReviewRisk, job_status,
    mixed_engines, review, review_risks, saved_scope,
};
pub use lock::CASTING_LOCK_FILE;

pub mod voice_assignment;
mod voices;

pub use voices::{
    AssignContext, MINOR_LINE_COUNT, VoiceEngineKind, VoiceInfo, assign_voices,
    assign_voices_with_relations, builtin_voices, catalog_for, voice_catalog,
    voice_supports_emotion, volc_supports_emotion, volc_voices,
};

mod apply;

pub use apply::{
    NewCharacter, RenameOutcome, ReviewDecision, apply_review, apply_review_at_version,
    apply_review_with_corrections, apply_with_assignment, check_new_character, discard_casting,
    rename_character, same_rule_pattern_segments, segment_rule_candidate,
};
