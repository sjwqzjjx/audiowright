// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 文本处理：分句、引号切分、语言检测、规范化、发音词典、标记解析。全部是纯函数。

mod lang;
mod markup;
mod quote;
mod segment;
mod sentence;

pub use lang::Lang;
pub use markup::{PAUSE_MAX_MS, PAUSE_MIN_MS, Piece, parse_pauses};
pub use quote::split_quotes;
pub use segment::{RawSegment, SegmentKind, TextWarning, segment_paragraph};
pub use sentence::{MAX_EN_WORDS, MAX_ZH_CHARS, limit_length, split_sentences};
