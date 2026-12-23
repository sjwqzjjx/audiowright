// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 建项目：建目录和表、复制源文件、写封面，再逐章分句、规范化、插入。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use aw_import::{ImportedBook, NodeKind, PreviewNode};
use aw_text::{Lang, Lexicon, NORMALIZER_VERSION};
use rusqlite::{Connection, OpenFlags, Transaction, params};

use crate::schema::{DB_FILE, configure, create_schema, new_book_seed, open_database, seed_to_sql};
use crate::segments::{self, NewSegment};
use crate::{ChapterKind, CreateOptions, Progress, ProjectError, ProjectSummary, SegmentStatus};

const SOURCE_DIR: &str = "source";
const COVER_FILE: &str = "cover.jpg";
const VOLUME_COVER_DIR: &str = "volume-covers";
/// 建项目时临时目录名里的标记：`.<名字>.partial-<随机>`。
const PARTIAL_MARK: &str = ".partial-";
/// M1 所有句子的说话人。
pub const NARRATOR: &str = "旁白";

/// 失败或取消时删掉整个半成品目录。
struct Cleanup {
    path: PathBuf,
    armed: bool,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if self.armed {
            // 尽力清理；清理失败不能掩盖原来的错误
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// 由导入结果建 `.awproj` 项目包。目标已存在时报错，不覆盖。
///
/// 先建到同一父目录下的隐藏临时目录 `.<名字>.partial-<随机>`，全部写完再改名成目标名
/// （同一个卷上的 rename 是原子的）。中途进程被杀、断电，目标名下不会出现半成品；
/// 残留的同名临时目录在下次建同名项目时清掉。
pub fn create_project(
    book: &ImportedBook,
    dest: &Path,
    options: &CreateOptions,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<ProjectSummary, ProjectError> {
    check_has_narration(book)?;
    if dest.symlink_metadata().is_ok() {
        return Err(ProjectError::AlreadyExists);
    }
    let (parent, name) = split_dest(dest)?;
    remove_stale_partials(parent, &name);
    let tmp = parent.join(format!("{}{:016x}", partial_prefix(&name), new_book_seed()));
    std::fs::create_dir(&tmp).map_err(create_dir_error)?;
    let mut guard = Cleanup {
        path: tmp.clone(),
        armed: true,
    };
    let mut summary = build(book, &tmp, options, progress, cancel)?;
    // rename 会用空目录替换空目录，所以改名前再确认一次目标不存在
    if dest.symlink_metadata().is_ok() {
        return Err(ProjectError::AlreadyExists);
    }
    std::fs::rename(&tmp, dest)?;
    guard.armed = false;
    summary.path = dest.to_path_buf();
    Ok(summary)
}

fn split_dest(dest: &Path) -> Result<(&Path, String), ProjectError> {
    let name = dest
        .file_name()
        .ok_or_else(|| ProjectError::Invalid("项目路径没有文件名".into()))?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok((parent, name.to_string_lossy().into_owned()))
}

fn partial_prefix(name: &str) -> String {
    format!(".{name}{PARTIAL_MARK}")
}

/// 清掉上次建同名项目时留下的临时目录（进程被杀、断电）。别的书的临时目录不动，
/// 它们可能正在被另一个窗口建。清理失败不影响这次建项目。
fn remove_stale_partials(parent: &Path, name: &str) {
    let prefix = partial_prefix(name);
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// 没有章，或者没有一章要朗读，建出来也是空项目，直接拒绝。
fn check_has_narration(book: &ImportedBook) -> Result<(), ProjectError> {
    let mut chapters = book.preview.chapters().peekable();
    if chapters.peek().is_none() {
        return Err(ProjectError::Invalid("书里没有任何章节".into()));
    }
    if !chapters.any(|c| c.narrate) {
        return Err(ProjectError::Invalid(
            "没有要朗读的章节，请至少勾选一章".into(),
        ));
    }
    Ok(())
}

fn create_dir_error(e: std::io::Error) -> ProjectError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ProjectError::Io("目标所在的文件夹不存在".into()),
        _ => e.into(),
    }
}

fn build(
    book: &ImportedBook,
    dest: &Path,
    options: &CreateOptions,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<ProjectSummary, ProjectError> {
    let p = &book.preview;
    let language = options.language.unwrap_or(p.language);
    let source_rel = copy_source(&p.source_path, dest)?;
    let cover_rel = write_file(dest, COVER_FILE, p.cover.as_deref())?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    let mut conn = open_database(&dest.join(DB_FILE), flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    configure(&conn)?;
    create_schema(&conn)?;
    let now = now_secs();
    conn.execute(
        "INSERT INTO book (title, author, language, structure, cover_path, source_path, \
         normalizer_version, created_at, updated_at, book_seed, import_complete) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, 0)",
        params![
            p.title,
            p.author,
            language.as_code(),
            options.structure.as_str(),
            cover_rel,
            source_rel,
            NORMALIZER_VERSION,
            now,
            seed_to_sql(new_book_seed())
        ],
    )?;
    let book_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO character (book_id, name, is_narrator) VALUES (?1, ?2, 1)",
        params![book_id, NARRATOR],
    )?;
    let narrator = conn.last_insert_rowid();
    let volumes = insert_volumes(&conn, dest, book_id, &p.nodes)?;
    let ctx = ChapterCtx {
        book,
        book_id,
        narrator,
        language,
        lexicon: Lexicon::empty(),
    };
    let (segment_count, char_count) = insert_chapters(&mut conn, &ctx, &volumes, progress, cancel)?;
    // 最后一步才标记建完；没走到这里的项目打开时报 Corrupt
    conn.execute(
        "UPDATE book SET import_complete = 1 WHERE id = ?1",
        params![book_id],
    )?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(ProjectSummary {
        path: dest.to_path_buf(),
        title: p.title.clone(),
        author: p.author.clone(),
        language,
        structure: options.structure,
        volume_count: u32::try_from(volumes.len()).unwrap_or(u32::MAX),
        chapter_count: u32::try_from(p.chapters().count()).unwrap_or(u32::MAX),
        segment_count,
        char_count,
    })
}

fn copy_source(source: &Path, dest: &Path) -> Result<String, ProjectError> {
    let name = source
        .file_name()
        .ok_or_else(|| ProjectError::Invalid("源文件路径没有文件名".into()))?;
    std::fs::create_dir(dest.join(SOURCE_DIR))?;
    std::fs::copy(source, dest.join(SOURCE_DIR).join(name))?;
    Ok(format!("{SOURCE_DIR}/{}", name.to_string_lossy()))
}

/// 有内容才写文件，返回相对项目包的路径。
fn write_file(
    dest: &Path,
    rel: &str,
    bytes: Option<&[u8]>,
) -> Result<Option<String>, ProjectError> {
    let Some(bytes) = bytes else { return Ok(None) };
    let path = dest.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(Some(rel.to_string()))
}

/// 插入卷，返回“预览节点 id → 卷行 id”。
fn insert_volumes(
    conn: &Connection,
    dest: &Path,
    book_id: i64,
    nodes: &[PreviewNode],
) -> Result<Vec<(u32, i64)>, ProjectError> {
    let mut out = Vec::new();
    for (idx, v) in nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .enumerate()
    {
        let rel = format!("{VOLUME_COVER_DIR}/{idx}.jpg");
        let cover = write_file(dest, &rel, v.cover.as_deref())?;
        conn.execute(
            "INSERT INTO volume (book_id, idx, title, cover_path) VALUES (?1, ?2, ?3, ?4)",
            params![
                book_id,
                i64::try_from(idx).unwrap_or(i64::MAX),
                v.title,
                cover
            ],
        )?;
        out.push((v.id, conn.last_insert_rowid()));
    }
    Ok(out)
}

struct ChapterCtx<'a> {
    book: &'a ImportedBook,
    book_id: i64,
    narrator: i64,
    language: Lang,
    lexicon: Lexicon,
}

/// 逐章处理：读段落 → 分句 → 规范化 → 一个事务插入。每章、每段之前检查取消，每章回报进度。
fn insert_chapters(
    conn: &mut Connection,
    ctx: &ChapterCtx<'_>,
    volumes: &[(u32, i64)],
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<(u32, u64), ProjectError> {
    let chapters: Vec<&PreviewNode> = ctx.book.preview.chapters().collect();
    let total = u32::try_from(chapters.len()).unwrap_or(u32::MAX);
    let (mut segment_count, mut chars) = (0u32, 0u64);
    for (idx, node) in chapters.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(ProjectError::Cancelled);
        }
        let volume_id = node
            .parent
            .and_then(|p| volumes.iter().find(|v| v.0 == p))
            .map(|v| v.1);
        let segs = chapter_segments(ctx, node, cancel)?;
        let tx = conn.transaction()?;
        insert_chapter(&tx, ctx, node, idx, volume_id, &segs)?;
        tx.commit()?;
        segment_count = segment_count.saturating_add(u32::try_from(segs.len()).unwrap_or(u32::MAX));
        chars += u64::from(node.char_count);
        let done = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        progress(Progress {
            done_chapters: done,
            total_chapters: total,
            chars,
        });
    }
    Ok((segment_count, chars))
}

/// 一章分句、规范化。每段之前检查取消：整章很长时也能及时响应。
fn chapter_segments(
    ctx: &ChapterCtx<'_>,
    node: &PreviewNode,
    cancel: &AtomicBool,
) -> Result<Vec<NewSegment>, ProjectError> {
    let mut segs = vec![segments::heading(&node.title, ctx.language, &ctx.lexicon)];
    for (i, para) in ctx.book.chapter_paragraphs(node).iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ProjectError::Cancelled);
        }
        let para_idx = u32::try_from(i + 1).unwrap_or(u32::MAX);
        segs.extend(segments::paragraph(
            para,
            para_idx,
            ctx.language,
            &ctx.lexicon,
        ));
    }
    Ok(segs)
}

fn insert_chapter(
    tx: &Transaction<'_>,
    ctx: &ChapterCtx<'_>,
    node: &PreviewNode,
    idx: usize,
    volume_id: Option<i64>,
    segs: &[NewSegment],
) -> Result<(), ProjectError> {
    tx.execute(
        "INSERT INTO chapter (book_id, volume_id, idx, title, kind, narrate, source_ref, \
         char_count, est_duration_ms, status) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            ctx.book_id,
            volume_id,
            i64::try_from(idx).unwrap_or(i64::MAX),
            node.title,
            ChapterKind::from(node.chapter_kind).as_str(),
            node.narrate,
            node.source_ref,
            node.char_count,
            i64::try_from(node.est_duration_ms).unwrap_or(i64::MAX),
            SegmentStatus::Pending.as_str()
        ],
    )?;
    let chapter_id = tx.last_insert_rowid();
    insert_segments(
        tx,
        chapter_id,
        0,
        Some(ctx.narrator),
        SegmentStatus::Pending,
        segs,
    )
}

/// 从 `first_idx` 起连续编号插入句子。
pub fn insert_segments(
    tx: &Transaction<'_>,
    chapter_id: i64,
    first_idx: u32,
    character_id: Option<i64>,
    status: SegmentStatus,
    segs: &[NewSegment],
) -> Result<(), ProjectError> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO segment (chapter_id, idx, para_idx, kind, text_raw, text_spoken, lang, \
         character_id, pause_ms, status, normalizer_version, text_uid, para_uid) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, lower(hex(randomblob(16))), printf('%d/%d',?1,?3))",
    )?;
    for (i, s) in segs.iter().enumerate() {
        let idx = first_idx.saturating_add(u32::try_from(i).unwrap_or(u32::MAX));
        stmt.execute(params![
            chapter_id,
            idx,
            s.para_idx,
            s.kind.as_str(),
            s.text_raw,
            s.text_spoken,
            s.lang.as_code(),
            character_id,
            s.pause_ms,
            status.as_str(),
            NORMALIZER_VERSION
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_chapter_book(dir: &Path, paragraphs: usize) -> ImportedBook {
        let body: String = (0..paragraphs)
            .map(|i| format!("第{i}段正文。\n\n"))
            .collect();
        let path = dir.join("书.txt");
        std::fs::write(&path, format!("第一章 甲\n\n{body}")).expect("写 TXT");
        aw_import::open_source(&path).expect("导入")
    }

    /// 整章一段很长时，取消要在章内生效，不能等这一章处理完。
    #[test]
    fn chapter_segments_checks_cancel_per_paragraph() {
        let dir = tempfile::tempdir().expect("临时目录");
        let book = one_chapter_book(dir.path(), 50);
        let ctx = ChapterCtx {
            book: &book,
            book_id: 1,
            narrator: 1,
            language: Lang::Zh,
            lexicon: Lexicon::empty(),
        };
        let node = book.preview.chapters().next().expect("章");
        let not_cancelled = AtomicBool::new(false);
        let segs = chapter_segments(&ctx, node, &not_cancelled).expect("没取消");
        assert_eq!(segs.len(), 51);
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            chapter_segments(&ctx, node, &cancelled),
            Err(ProjectError::Cancelled)
        ));
    }
}
