// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导入会话：解析源文件、持有当前预览（段落留在 Rust 里，不复制进 FFI）、编辑预览、建项目。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use aw_import::ImportedBook;

use crate::errors::{ImportError, ProjectError};
use crate::project::{ProjectCreateOptions, ProjectSummary};
use crate::render::CancelToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SourceFormat {
    Epub,
    Txt,
    Markdown,
    Mobi,
    Azw3,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ImportNodeKind {
    Volume,
    Chapter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChapterKind {
    Body,
    Front,
    Back,
}

/// 预览树上的一个节点（卷或章）。卷的字数、时长是子章之和。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PreviewNode {
    pub id: u32,
    pub kind: ImportNodeKind,
    pub parent: Option<u32>,
    pub title: String,
    pub chapter_kind: ChapterKind,
    pub narrate: bool,
    pub char_count: u32,
    pub est_duration_ms: u64,
    pub source_ref: Option<String>,
    pub paragraph_count: u32,
    pub has_cover: bool,
    /// 拿不准：留作正文（默认朗读），但可能是前置页，预览里提示“可能是前置页”。
    pub maybe_front: bool,
}

/// 朗读章里的引号台词统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct DialogueStats {
    /// 引号台词片段数。
    pub dialogue_segments: u32,
    /// 台词里的文字数。
    pub dialogue_chars: u64,
    /// 朗读章的文字数。
    pub total_chars: u64,
}

/// PDF 书签（PDFKit 的 outline，先序排列）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PdfOutlineEntry {
    pub title: String,
    /// 指向的页，从 0 起。
    pub page_index: u32,
    /// 深度，从 0 起。
    pub depth: u32,
}

/// PDF 元数据（PDFKit 的 documentAttributes）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PdfMeta {
    pub title: Option<String>,
    pub author: Option<String>,
}

/// 导入向导显示的预览：卷章树、汇总和警告。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ImportPreview {
    pub source_path: String,
    pub format: SourceFormat,
    pub title: String,
    pub author: Option<String>,
    /// "zh" / "en"
    pub language: String,
    pub cover: Option<Vec<u8>>,
    pub has_volumes: bool,
    pub volume_count: u32,
    pub chapter_count: u32,
    pub total_chars: u64,
    pub total_duration_ms: u64,
    pub nodes: Vec<PreviewNode>,
    pub warnings: Vec<String>,
}

/// 建项目进度。每章至多回报一次，超过 20 次/秒时合并（最后一章一定回报）。
///
/// **线程约束**：在 Rust 的后台线程上同步调用，必须立即返回；更新界面时自己切到 MainActor。
#[uniffi::export(with_foreign)]
pub trait ImportProgressListener: Send + Sync {
    fn on_progress(&self, done_chapters: u32, total_chapters: u32, chars: u64);
}

/// 进度回报的最小间隔（20 次/秒）。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

#[derive(uniffi::Object)]
pub struct ImportSession {
    book: Mutex<ImportedBook>,
}

impl ImportSession {
    fn lock(&self) -> Result<MutexGuard<'_, ImportedBook>, ImportError> {
        self.book.lock().map_err(|_| ImportError::Io {
            message: "内部错误：导入会话状态损坏".into(),
        })
    }

    /// 对当前结果做一次编辑，成功就替换并返回新预览。
    fn edit(
        &self,
        f: impl FnOnce(&ImportedBook) -> Result<ImportedBook, aw_import::EditError>,
    ) -> Result<ImportPreview, ImportError> {
        let mut book = self.lock()?;
        let next = f(&book)?;
        let preview = to_preview(&next);
        *book = next;
        Ok(preview)
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl ImportSession {
    /// 解析源文件并生成预览。大书要几百毫秒，请在后台线程调用。
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, ImportError> {
        let book = aw_import::open_source(&PathBuf::from(path))?;
        Ok(Arc::new(Self {
            book: Mutex::new(book),
        }))
    }

    /// PDF：App 用 PDFKit 抽出每页文字（行之间 `\n`）、书签和元数据，这里组装成预览。
    /// 没有文字层时返回 `UnsupportedFormat`（中文说明）。
    #[uniffi::constructor]
    pub fn import_pdf_extracted(
        source_path: String,
        pages: Vec<String>,
        outline: Vec<PdfOutlineEntry>,
        meta: PdfMeta,
    ) -> Result<Arc<Self>, ImportError> {
        let extract = aw_import::PdfExtract {
            pages,
            outline: outline
                .into_iter()
                .map(|o| aw_import::PdfOutlineEntry {
                    title: o.title,
                    page_index: o.page_index,
                    depth: o.depth,
                })
                .collect(),
            title: meta.title,
            author: meta.author,
        };
        let book = aw_import::import_pdf_extracted(&PathBuf::from(source_path), &extract)?;
        Ok(Arc::new(Self {
            book: Mutex::new(book),
        }))
    }

    pub fn preview(&self) -> ImportPreview {
        match self.book.lock() {
            Ok(book) => to_preview(&book),
            Err(poisoned) => to_preview(&poisoned.into_inner()),
        }
    }

    /// 某章开头最多 `max_chars` 个字（段落之间用换行连接），向导里查看用。
    pub fn chapter_excerpt(&self, node_id: u32, max_chars: u32) -> Result<String, ImportError> {
        let book = self.lock()?;
        let node = book
            .preview
            .node(node_id)
            .ok_or_else(|| ImportError::InvalidEdit {
                message: format!("找不到节点 {node_id}"),
            })?;
        let limit = usize::try_from(max_chars).unwrap_or(usize::MAX);
        Ok(book
            .chapter_paragraphs(node)
            .join("\n")
            .chars()
            .take(limit)
            .collect())
    }

    /// 朗读章里的引号台词统计（只数文字，不数标点、引号和空白）。向导据此推荐单人 / 多人。
    pub fn dialogue_stats(&self) -> DialogueStats {
        let book = match self.book.lock() {
            Ok(book) => book,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut stats = DialogueStats::default();
        for node in book.preview.chapters().filter(|n| n.narrate) {
            for paragraph in book.chapter_paragraphs(node) {
                for (kind, piece) in aw_text::split_quotes(paragraph) {
                    let chars = piece.chars().filter(|c| c.is_alphanumeric()).count();
                    let chars = u64::try_from(chars).unwrap_or(u64::MAX);
                    stats.total_chars = stats.total_chars.saturating_add(chars);
                    if kind == aw_text::SegmentKind::Dialogue && chars > 0 {
                        stats.dialogue_chars = stats.dialogue_chars.saturating_add(chars);
                        stats.dialogue_segments = stats.dialogue_segments.saturating_add(1);
                    }
                }
            }
        }
        stats
    }

    pub fn merge_into_previous(&self, node_id: u32) -> Result<ImportPreview, ImportError> {
        self.edit(|b| aw_import::merge_into_previous(b, node_id))
    }

    pub fn split_at(
        &self,
        node_id: u32,
        paragraph_index: u32,
        new_title: String,
    ) -> Result<ImportPreview, ImportError> {
        self.edit(|b| aw_import::split_at(b, node_id, paragraph_index, &new_title))
    }

    pub fn set_kind(
        &self,
        node_id: u32,
        kind: ImportNodeKind,
    ) -> Result<ImportPreview, ImportError> {
        let kind = match kind {
            ImportNodeKind::Volume => aw_import::NodeKind::Volume,
            ImportNodeKind::Chapter => aw_import::NodeKind::Chapter,
        };
        self.edit(|b| aw_import::set_kind(b, node_id, kind))
    }

    pub fn set_narrate(&self, node_id: u32, narrate: bool) -> Result<ImportPreview, ImportError> {
        self.edit(|b| aw_import::set_narrate(b, node_id, narrate))
    }

    pub fn rename(&self, node_id: u32, title: String) -> Result<ImportPreview, ImportError> {
        self.edit(|b| aw_import::rename(b, node_id, &title))
    }

    /// 用当前预览建项目。在 tokio 的 blocking 线程上跑，不阻塞调用方。
    /// 取消用 `cancel`（UniFFI 不会把 Swift 的 Task 取消传过来）；取消或失败时删掉半成品目录。
    pub async fn create_project(
        &self,
        dest: String,
        options: ProjectCreateOptions,
        listener: Arc<dyn ImportProgressListener>,
        cancel: Arc<CancelToken>,
    ) -> Result<ProjectSummary, ProjectError> {
        let book = self
            .lock()
            .map_err(|e| ProjectError::internal(&e.to_string()))?
            .clone();
        let opts = options.to_core()?;
        let task = tokio::task::spawn_blocking(move || {
            let mut throttle = Throttle::default();
            let mut report = |p: aw_project::Progress| {
                if throttle.ready(p.done_chapters == p.total_chapters) {
                    listener.on_progress(p.done_chapters, p.total_chapters, p.chars);
                }
            };
            aw_project::create_project(
                &book,
                &PathBuf::from(dest),
                &opts,
                &mut report,
                cancel.flag(),
            )
        });
        let summary = task
            .await
            .map_err(|e| ProjectError::internal(&e.to_string()))??;
        Ok(ProjectSummary::from(summary))
    }
}

/// 进度节流：距上次回报不到 50 ms 的跳过，最后一次一定回报。
#[derive(Default)]
struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    fn ready(&mut self, last_one: bool) -> bool {
        let now = Instant::now();
        let due = self
            .last
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL);
        if due || last_one {
            self.last = Some(now);
        }
        due || last_one
    }
}

fn to_preview(book: &ImportedBook) -> ImportPreview {
    let p = &book.preview;
    let nodes: Vec<PreviewNode> = p.nodes.iter().map(to_node).collect();
    let chapters = p.chapters();
    let (chars, ms) = chapters.fold((0u64, 0u64), |(c, m), n| {
        (c + u64::from(n.char_count), m + n.est_duration_ms)
    });
    let count = |k: ImportNodeKind| {
        u32::try_from(nodes.iter().filter(|n| n.kind == k).count()).unwrap_or(u32::MAX)
    };
    ImportPreview {
        source_path: p.source_path.to_string_lossy().into_owned(),
        format: match p.format {
            aw_import::SourceFormat::Epub => SourceFormat::Epub,
            aw_import::SourceFormat::Txt => SourceFormat::Txt,
            aw_import::SourceFormat::Markdown => SourceFormat::Markdown,
            aw_import::SourceFormat::Mobi => SourceFormat::Mobi,
            aw_import::SourceFormat::Azw3 => SourceFormat::Azw3,
            aw_import::SourceFormat::Pdf => SourceFormat::Pdf,
        },
        title: p.title.clone(),
        author: p.author.clone(),
        language: p.language.as_code().to_string(),
        cover: p.cover.clone(),
        has_volumes: p.has_volumes,
        volume_count: count(ImportNodeKind::Volume),
        chapter_count: count(ImportNodeKind::Chapter),
        total_chars: chars,
        total_duration_ms: ms,
        warnings: p.warnings.iter().map(|w| w.message.clone()).collect(),
        nodes,
    }
}

fn to_node(n: &aw_import::PreviewNode) -> PreviewNode {
    PreviewNode {
        id: n.id,
        kind: match n.kind {
            aw_import::NodeKind::Volume => ImportNodeKind::Volume,
            aw_import::NodeKind::Chapter => ImportNodeKind::Chapter,
        },
        parent: n.parent,
        title: n.title.clone(),
        chapter_kind: chapter_kind(n.chapter_kind),
        narrate: n.narrate,
        char_count: n.char_count,
        est_duration_ms: n.est_duration_ms,
        source_ref: n.source_ref.clone(),
        paragraph_count: n.paragraphs.end.saturating_sub(n.paragraphs.start),
        has_cover: n.cover.is_some(),
        maybe_front: n.maybe_front,
    }
}

fn chapter_kind(k: aw_import::ChapterKind) -> ChapterKind {
    match k {
        aw_import::ChapterKind::Body => ChapterKind::Body,
        aw_import::ChapterKind::Front => ChapterKind::Front,
        aw_import::ChapterKind::Back => ChapterKind::Back,
    }
}
