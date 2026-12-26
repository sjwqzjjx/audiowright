// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 文本处理：分句、引号切分、语言检测、规范化、发音词典、标记解析。全部是纯函数。

mod detect;
mod lang;
mod markup;
mod mention;
mod normalize;
mod quote;
mod scene;
mod segment;
mod sentence;
pub mod sys_error;

pub use detect::detect_lang;
pub use lang::Lang;
pub use markup::{PAUSE_MAX_MS, PAUSE_MIN_MS, Piece, parse_pauses};
pub use mention::is_mention;
pub use normalize::{Lexicon, NORMALIZER_VERSION, normalize};
pub use quote::split_quotes;
pub use scene::is_scene_break;
pub use segment::{RawSegment, SegmentKind, TextWarning, segment_paragraph};
pub use sentence::{MAX_EN_WORDS, MAX_ZH_CHARS, limit_length, split_sentences};
