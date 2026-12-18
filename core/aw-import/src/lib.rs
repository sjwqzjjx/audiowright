// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 读源文件（EPUB / TXT / Markdown）生成导入预览，并提供预览编辑操作。

mod build;
mod classify;
mod edit;
mod encoding;
mod epub;
mod error;
mod headings;
mod model;
mod stats;
mod txt;

use std::path::Path;

pub use classify::{EN_WORDS_PER_SEC, ZH_CHARS_PER_SEC, classify_title, est_duration_ms};
pub use edit::{EditError, merge_into_previous, rename, set_kind, set_narrate, split_at};
pub use error::ImportError;
pub use model::{
    ChapterKind, ImportPreview, ImportWarning, ImportedBook, NodeKind, PreviewNode, SourceFormat,
};
pub use stats::recompute;

/// 按扩展名打开源文件，生成预览。
pub fn open_source(path: &Path) -> Result<ImportedBook, ImportError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "txt" | "text" => txt::read(path, SourceFormat::Txt),
        "md" | "markdown" => txt::read(path, SourceFormat::Markdown),
        "epub" => epub::read(path),
        _ => Err(ImportError::UnsupportedFormat),
    }
}
