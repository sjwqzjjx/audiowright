// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 读源文件（EPUB / MOBI / AZW3 / TXT / Markdown；PDF 由 App 抽取文字后交给 `import_pdf_extracted`）生成导入预览，并提供预览编辑操作。

mod build;
mod classify;
mod edit;
mod encoding;
mod epub;
mod error;
mod guard;
mod headings;
mod markdown;
mod matter;
mod mobi;
mod model;
mod numbering;
mod pdf;
mod stats;
mod txt;

use std::path::Path;

pub use classify::{EN_WORDS_PER_SEC, ZH_CHARS_PER_SEC, classify_title, est_duration_ms};
pub use edit::{EditError, merge_into_previous, rename, set_kind, set_narrate, split_at};
pub use error::ImportError;
pub use guard::guarded;
pub use model::{
    ChapterKind, ImportPreview, ImportWarning, ImportedBook, NodeKind, PreviewNode, SourceFormat,
};
pub use pdf::{PdfExtract, PdfOutlineEntry, import_pdf_extracted};
pub use stats::recompute;

/// 没有任何可朗读正文时的提示。
const NO_TEXT: &str = "没有找到可以朗读的正文（可能是纯图片的书或空文件）";

/// 按扩展名打开源文件，生成预览。一章正文都没有时报错，不让用户建出空项目。
pub fn open_source(path: &Path) -> Result<ImportedBook, ImportError> {
    guarded(|| require_chapters(read_source(path)?))
}

/// 一章正文都没有时报错（所有格式共用，包括 PDF）。
pub(crate) fn require_chapters(book: ImportedBook) -> Result<ImportedBook, ImportError> {
    if book.preview.chapters().next().is_none() {
        return Err(ImportError::Corrupt(NO_TEXT.into()));
    }
    Ok(book)
}

fn read_source(path: &Path) -> Result<ImportedBook, ImportError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "txt" | "text" => txt::read(path, SourceFormat::Txt),
        "md" | "markdown" => markdown::read(path),
        "epub" => epub::read(path),
        "mobi" | "azw3" | "azw" | "prc" => mobi::read(path),
        _ => Err(ImportError::UnsupportedFormat),
    }
}
