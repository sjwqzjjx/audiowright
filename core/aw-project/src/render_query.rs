// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染进度查询：章 / 卷 / 全书的聚合状态、队列面板、句子的音频文件。
//! 都是聚合 SQL，不逐句加载。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::params;

use crate::{JobState, Project, ProjectError, SegmentKind, SegmentStatus};

/// 缓存目录（相对项目包）。
pub const AUDIO_CACHE_DIR: &str = "cache/audio";

/// 缓存文件路径：`<项目>/cache/audio/<键前 2 位>/<键>.wav`。
pub fn cache_file(project_dir: &Path, key: &str) -> PathBuf {
    let prefix = key.get(..2).unwrap_or(key);
    project_dir
        .join(AUDIO_CACHE_DIR)
        .join(prefix)
        .join(format!("{key}.wav"))
}

/// 拼接一章时每句需要的信息（一条 SQL 读出整章）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblySegment {
    pub id: i64,
    pub character_id: Option<i64>,
    pub text_uid: String,
    pub para_uid: String,
    pub text_version: i64,
    pub text_raw: String,
    pub idx: u32,
    pub kind: SegmentKind,
    pub para_idx: u32,
    pub pause_ms: Option<u32>,
    pub status: SegmentStatus,
    /// 朗读文本去掉空白后为空（渲染器把这种句子直接置就绪、不写缓存）。
    pub blank: bool,
    /// 就绪且缓存文件存在时的绝对路径。
    pub audio_path: Option<PathBuf>,
    /// 内容版本号（内容、换一版、档位变化时 + 1）。
    pub rev: i64,
}

/// 一章前若干句的摘要：句数、rev 之和、就绪句数。两次读之间这些句子有任何内容变化、
/// 换一版、增删，摘要都会变；可以逐句累加（[`AssemblyDigest::with`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AssemblyDigest {
    pub count: u64,
    pub rev_sum: i64,
    pub ready: u64,
}

impl AssemblyDigest {
    /// 加上一句后的摘要。
    pub fn with(self, s: &AssemblySegment) -> Self {
        Self {
            count: self.count + 1,
            rev_sum: self.rev_sum + s.rev,
            ready: self.ready + u64::from(s.status == SegmentStatus::Ready),
        }
    }
}

const ASSEMBLY_COLUMNS: &str = "id, idx, kind, para_idx, pause_ms, status, text_spoken, render_key, rev, \
     character_id, text_uid, para_uid, text_version, text_raw, \
     EXISTS(SELECT 1 FROM ready_check WHERE ready_check.segment_id = segment.id)";
/// 增量读时每批读多少句。
const ASSEMBLY_CHUNK: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderStatus {
    pub total: u32,
    pub ready: u32,
    pub failed: u32,
    pub rendering: u32,
    /// 还没就绪部分的预计音频时长：Σ 章预计时长 × 未就绪句 / 总句。
    pub est_remaining_ms: u64,
}

/// 一个排队中或已完成任务的章的句子计数（渲染器维护进度用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChapterProgress {
    pub chapter_id: i64,
    pub state: JobState,
    pub total: u32,
    pub ready: u32,
    pub failed: u32,
}

/// 队列面板的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedChapter {
    pub chapter_id: i64,
    pub title: String,
    pub volume_title: Option<String>,
    pub ready: u32,
    pub total: u32,
    pub state: JobState,
}

/// 进程内全量进度聚合（扫所有排队 / 完成章的句子）的次数。诊断用：渲染器只应在启动、
/// 排队时做这种扫描，不应在渲染过程中周期性地做。
static AGGREGATE_SCANS: AtomicU64 = AtomicU64::new(0);

#[doc(hidden)]
pub fn aggregate_scans() -> u64 {
    AGGREGATE_SCANS.load(Ordering::Relaxed)
}

fn count_scan() {
    AGGREGATE_SCANS.fetch_add(1, Ordering::Relaxed);
}

const STATUS_BY_CHAPTER: &str = "SELECT COUNT(s.id), \
     COALESCE(SUM(s.status = 'Ready'), 0), COALESCE(SUM(s.status = 'Failed'), 0), \
     COALESCE(SUM(s.status = 'Rendering'), 0), c.est_duration_ms \
     FROM chapter c LEFT JOIN segment s ON s.chapter_id = c.id";

impl Project {
    /// 短读事务内冻结修订、章列表、导出设置与字幕。提交后才开始耗时的编码。
    pub fn read_export_snapshot<T, E: From<ProjectError>>(
        &self,
        read: impl FnOnce(i64) -> Result<T, E>,
    ) -> Result<T, E> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(ProjectError::from)?;
        let result = read(self.edit_revision()?)?;
        tx.commit().map_err(ProjectError::from)?;
        Ok(result)
    }

    fn aggregate_status(&self, cond: &str, param: i64) -> Result<RenderStatus, ProjectError> {
        let sql = format!("{STATUS_BY_CHAPTER} WHERE {cond} GROUP BY c.id");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([param], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, u32>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = RenderStatus::default();
        for row in rows {
            let (total, ready, failed, rendering, est) = row?;
            out.total += total;
            out.ready += ready;
            out.failed += failed;
            out.rendering += rendering;
            if total > 0 {
                let est = u64::try_from(est).unwrap_or(0);
                out.est_remaining_ms += est * u64::from(total - ready) / u64::from(total);
            }
        }
        Ok(out)
    }

    /// 一章全部句子的状态（不论是否朗读）。
    pub fn chapter_render_status(&self, chapter_id: i64) -> Result<RenderStatus, ProjectError> {
        self.aggregate_status("c.id = ?1", chapter_id)
    }

    /// 一卷里朗读的章。
    pub fn volume_render_status(&self, volume_id: i64) -> Result<RenderStatus, ProjectError> {
        self.aggregate_status("c.volume_id = ?1 AND c.narrate = 1", volume_id)
    }

    /// 全书朗读的章。
    pub fn book_render_status(&self) -> Result<RenderStatus, ProjectError> {
        self.aggregate_status("c.book_id = ?1 AND c.narrate = 1", self.book_id)
    }

    /// 队列面板：排队中的在前（按调度顺序），其余按排队时间倒序。
    pub fn queue(&self) -> Result<Vec<QueuedChapter>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT j.chapter_id, c.title, v.title, j.state, \
             (SELECT COUNT(*) FROM segment s WHERE s.chapter_id = c.id AND s.status = 'Ready'), \
             (SELECT COUNT(*) FROM segment s WHERE s.chapter_id = c.id) \
             FROM render_job j JOIN chapter c ON c.id = j.chapter_id \
             LEFT JOIN volume v ON v.id = c.volume_id \
             WHERE c.book_id = ?1 \
             ORDER BY j.state = 'Queued' DESC, \
             CASE WHEN j.state = 'Queued' THEN -j.priority ELSE 0 END, \
             CASE WHEN j.state = 'Queued' THEN j.enqueued_at ELSE -j.enqueued_at END, c.idx",
        )?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, u32>(4)?,
                r.get::<_, u32>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (chapter_id, title, volume_title, state, ready, total) = row?;
            Ok(QueuedChapter {
                chapter_id,
                title,
                volume_title,
                ready,
                total,
                state: JobState::parse(&state)?,
            })
        })
        .collect()
    }

    /// 进度事件的口径（按渲染队列）：排队中的章里还没就绪且没失败的句数，
    /// 以及排队中和已完成的章里就绪、失败的句数。返回 (queued, ready, failed)。
    pub fn progress_counts(&self) -> Result<(u32, u32, u32), ProjectError> {
        count_scan();
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(j.state = 'Queued' AND s.status NOT IN ('Ready', 'Failed')), 0), \
             COALESCE(SUM(s.status = 'Ready'), 0), COALESCE(SUM(s.status = 'Failed'), 0) \
             FROM segment s JOIN render_job j ON j.chapter_id = s.chapter_id \
             WHERE j.state IN ('Queued', 'Done')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    }

    /// 排队中和已完成的任务按章聚合。
    /// 渲染器启动和排队时调一次，之后在内存里按章增量维护。
    pub fn progress_by_chapter(&self) -> Result<Vec<ChapterProgress>, ProjectError> {
        count_scan();
        let mut stmt = self.conn.prepare_cached(
            "SELECT j.chapter_id, j.state, COUNT(s.id), \
             COALESCE(SUM(s.status = 'Ready'), 0), COALESCE(SUM(s.status = 'Failed'), 0) \
             FROM render_job j LEFT JOIN segment s ON s.chapter_id = j.chapter_id \
             WHERE j.state IN ('Queued', 'Done') GROUP BY j.chapter_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, u32>(3)?,
                r.get::<_, u32>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (chapter_id, state, total, ready, failed) = row?;
            Ok(ChapterProgress {
                chapter_id,
                state: JobState::parse(&state)?,
                total,
                ready,
                failed,
            })
        })
        .collect()
    }

    /// 一章全部句子的拼接输入，按 idx 排序。
    pub fn assembly_segments(&self, chapter_id: i64) -> Result<Vec<AssemblySegment>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {ASSEMBLY_COLUMNS} FROM segment WHERE chapter_id = ?1 ORDER BY idx"
        ))?;
        let rows = stmt.query_map([chapter_id], |r| self.assembly_row(r))?;
        rows.map(|row| row?).collect()
    }

    /// 增量读一章：在同一个读事务里返回 idx < `from_idx` 的句子摘要，以及从 `from_idx` 起按顺序
    /// 读到的句子，读到 `stop` 返回 true 的那一句（含）或章末为止。只读需要的部分，
    /// 开销与新读的句数成正比（摘要是一条聚合 SQL）。
    pub fn assembly_segments_until(
        &self,
        chapter_id: i64,
        from_idx: u32,
        stop: &mut dyn FnMut(&AssemblySegment) -> bool,
    ) -> Result<(AssemblyDigest, Vec<AssemblySegment>), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let digest = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(rev), 0), COALESCE(SUM(status = 'Ready'), 0) \
             FROM segment WHERE chapter_id = ?1 AND idx < ?2",
            params![chapter_id, from_idx],
            |r| {
                Ok(AssemblyDigest {
                    count: r.get::<_, i64>(0)?.max(0) as u64,
                    rev_sum: r.get(1)?,
                    ready: r.get::<_, i64>(2)?.max(0) as u64,
                })
            },
        )?;
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {ASSEMBLY_COLUMNS} FROM segment WHERE chapter_id = ?1 AND idx >= ?2 \
             ORDER BY idx LIMIT ?3"
        ))?;
        let mut out = Vec::new();
        let mut next = from_idx;
        'chunks: loop {
            let chunk = stmt
                .query_map(params![chapter_id, next, ASSEMBLY_CHUNK], |r| {
                    self.assembly_row(r)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let full = chunk.len() == ASSEMBLY_CHUNK as usize;
            for row in chunk {
                let seg = row?;
                next = seg.idx + 1;
                let done = stop(&seg);
                out.push(seg);
                if done {
                    break 'chunks;
                }
            }
            if !full {
                break;
            }
        }
        drop(stmt);
        tx.commit()?;
        Ok((digest, out))
    }

    fn assembly_row(
        &self,
        r: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<Result<AssemblySegment, ProjectError>> {
        let id: i64 = r.get(0)?;
        let idx: u32 = r.get(1)?;
        let kind: String = r.get(2)?;
        let para_idx: u32 = r.get(3)?;
        let pause_ms: Option<u32> = r.get(4)?;
        let status: String = r.get(5)?;
        let spoken: String = r.get(6)?;
        let key: Option<String> = r.get(7)?;
        let rev: i64 = r.get(8)?;
        let character_id = r.get(9)?;
        let text_uid = r.get(10)?;
        let para_uid = r.get(11)?;
        let text_version = r.get(12)?;
        let text_raw = r.get(13)?;
        // 撤销恢复出的就绪还没按当前配置复核（见 ready_check.rs）：旧音频可能是旧声音、旧档位的，
        // 复核前不拿来播放和导出
        let unchecked: bool = r.get(14)?;
        Ok((|| {
            let status = SegmentStatus::parse(&status)?;
            let audio_path = match key {
                Some(k) if status == SegmentStatus::Ready && !unchecked => {
                    Some(cache_file(&self.path, &k)).filter(|p| p.is_file())
                }
                _ => None,
            };
            Ok(AssemblySegment {
                id,
                character_id,
                text_uid,
                para_uid,
                text_version,
                text_raw,
                idx,
                kind: SegmentKind::parse(&kind)?,
                para_idx,
                pause_ms,
                status,
                blank: spoken.trim().is_empty(),
                audio_path,
                rev,
            })
        })())
    }

    /// 就绪且缓存文件存在时返回音频文件的绝对路径（播放和拼接用）。
    pub fn segment_audio_path(&self, segment_id: i64) -> Result<Option<PathBuf>, ProjectError> {
        let (status, key): (String, Option<String>) = self.conn.query_row(
            "SELECT status, render_key FROM segment WHERE id = ?1",
            params![segment_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let path = match key {
            Some(k) if status == "Ready" => cache_file(&self.path, &k),
            _ => return Ok(None),
        };
        Ok(path.is_file().then_some(path))
    }
}
