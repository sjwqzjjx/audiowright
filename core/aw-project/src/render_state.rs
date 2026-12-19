// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染状态机与任务表：调度器选句、改状态、排队都走这里。
//! 状态机：Pending/Stale → Rendering → Ready | Failed。

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use aw_text::Lang;
use rusqlite::{Row, params};

use crate::create::now_secs;
use crate::{Emotion, JobState, Project, ProjectError, SegmentKind, SegmentStatus};

/// 调度一句需要的全部输入。
#[derive(Debug, Clone, PartialEq)]
pub struct RenderCandidate {
    pub id: i64,
    pub chapter_id: i64,
    pub idx: u32,
    pub kind: SegmentKind,
    pub text_spoken: String,
    pub lang: Lang,
    pub pause_ms: Option<u32>,
    /// “换一版”的次数，参与 seed。
    pub nonce: u32,
    pub status: SegmentStatus,
    pub render_key: Option<String>,
    /// 说话人的声音（M1 旁白未设置时为空）。
    pub character_voice: Option<String>,
    /// 说话人是旁白角色（旁白句用书的默认声音）。没有说话人时也按旁白处理。
    pub is_narrator: bool,
    /// 单句换声音（最优先）。
    pub voice_override: Option<String>,
    /// 台词的情绪与强度（没选角过为空，按平静）。
    pub emotion: Option<Emotion>,
    pub intensity: Option<f32>,
    /// 内容版本号：改字、改词典、换一版都会 + 1。写回结果时比对它。
    pub rev: i64,
}

/// 火山引擎合成的句子记录的“档位”（不随本机模型档位变化）。
pub const CLOUD_PROFILE_VOLC: &str = "volc";

/// 一句合成完成后写回的信息。Pause 句和空白句没有 `render_key`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyInfo {
    pub render_key: Option<String>,
    /// 推理服务实际用的模型（内存不够时可能回退，与档位不同）。
    pub model_id: Option<String>,
    /// 合成时的首选模型档位（进了缓存键）。
    pub model_profile: Option<String>,
    pub duration_ms: u32,
}

const CANDIDATE_SELECT: &str = "SELECT s.id, s.chapter_id, s.idx, s.kind, s.text_spoken, s.lang, \
     s.pause_ms, s.nonce, s.status, s.render_key, k.voice_id, s.rev, \
     COALESCE(k.is_narrator, 1), s.voice_override, s.emotion, s.intensity \
     FROM segment s JOIN chapter c ON c.id = s.chapter_id \
     LEFT JOIN character k ON k.id = s.character_id";

type RawCandidate = (RenderCandidate, String, String, String, Option<String>);

fn candidate_from_row(r: &Row<'_>) -> rusqlite::Result<RawCandidate> {
    let c = RenderCandidate {
        id: r.get(0)?,
        chapter_id: r.get(1)?,
        idx: r.get(2)?,
        kind: SegmentKind::Narration,
        text_spoken: r.get(4)?,
        lang: Lang::Zh,
        pause_ms: r.get(6)?,
        nonce: r.get(7)?,
        status: SegmentStatus::Pending,
        render_key: r.get(9)?,
        character_voice: r.get(10)?,
        rev: r.get(11)?,
        is_narrator: r.get(12)?,
        voice_override: r.get(13)?,
        emotion: None,
        intensity: r.get::<_, Option<f64>>(15)?.map(|v| v as f32),
    };
    Ok((c, r.get(3)?, r.get(5)?, r.get(8)?, r.get(14)?))
}

fn finish((c, kind, lang, status, emotion): RawCandidate) -> Result<RenderCandidate, ProjectError> {
    Ok(RenderCandidate {
        emotion: emotion.as_deref().map(Emotion::parse).transpose()?,
        kind: SegmentKind::parse(&kind)?,
        lang: Lang::from_code(&lang).unwrap_or(Lang::Zh),
        status: SegmentStatus::parse(&status)?,
        ..c
    })
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// 查不到行时返回 None，其他错误照常返回。
fn optional<T>(r: rusqlite::Result<T>) -> Result<Option<T>, ProjectError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn ensure_found(rows: usize) -> Result<(), ProjectError> {
    if rows == 0 {
        Err(ProjectError::Invalid("找不到对应的句子".into()))
    } else {
        Ok(())
    }
}

impl Project {
    fn query_candidates(
        &self,
        where_order: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<RenderCandidate>, ProjectError> {
        let sql = format!("{CANDIDATE_SELECT} {where_order}");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params, candidate_from_row)?;
        rows.map(|r| finish(r?)).collect()
    }

    pub fn candidate(&self, segment_id: i64) -> Result<RenderCandidate, ProjectError> {
        self.find_candidate(segment_id)?
            .ok_or_else(|| ProjectError::Invalid("找不到对应的句子".into()))
    }

    /// 句子已被删除时返回 None。
    pub fn find_candidate(&self, segment_id: i64) -> Result<Option<RenderCandidate>, ProjectError> {
        Ok(self
            .query_candidates("WHERE s.id = ?1", [segment_id])?
            .pop())
    }

    /// 章里第 `idx` 句的 id（句子被删除重建后，按位置找回新句）。
    pub fn segment_id_at(&self, chapter_id: i64, idx: u32) -> Result<Option<i64>, ProjectError> {
        optional(self.conn.query_row(
            "SELECT id FROM segment WHERE chapter_id = ?1 AND idx = ?2",
            params![chapter_id, idx],
            |r| r.get(0),
        ))
    }

    /// 全书顺序从 `segment_id` 起（含）取 `limit` 句，只看朗读的章，不过滤状态。
    /// 起点句子已被删除时返回 None。
    pub fn lookahead_from(
        &self,
        segment_id: i64,
        limit: u32,
    ) -> Result<Option<Vec<RenderCandidate>>, ProjectError> {
        let start: Option<(i64, u32, u32)> = optional(self.conn.query_row(
            "SELECT s.chapter_id, c.idx, s.idx FROM segment s JOIN chapter c ON c.id = s.chapter_id \
             WHERE s.id = ?1",
            [segment_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ))?;
        let Some((chapter_id, chapter_idx, seg_idx)) = start else {
            return Ok(None);
        };
        let mut out = self.query_candidates(
            "WHERE s.chapter_id = ?1 AND c.narrate = 1 AND s.idx >= ?2 ORDER BY s.idx LIMIT ?3",
            params![chapter_id, seg_idx, limit],
        )?;
        let mut after = chapter_idx;
        while out.len() < limit as usize {
            let next: Option<(i64, u32)> = optional(self.conn.query_row(
                "SELECT id, idx FROM chapter WHERE book_id = ?1 AND idx > ?2 AND narrate = 1 \
                 ORDER BY idx LIMIT 1",
                params![self.book_id, after],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ))?;
            let Some((id, idx)) = next else { break };
            let rest = limit - u32::try_from(out.len()).unwrap_or(limit);
            out.extend(self.query_candidates(
                "WHERE s.chapter_id = ?1 ORDER BY s.idx LIMIT ?2",
                params![id, rest],
            )?);
            after = idx;
        }
        Ok(Some(out))
    }

    /// 章里待合成（Pending / Stale）的句子，按句序。不朗读的章返回空。
    pub fn unready_in_chapter(
        &self,
        chapter_id: i64,
        limit: u32,
    ) -> Result<Vec<RenderCandidate>, ProjectError> {
        self.query_candidates(
            "WHERE s.chapter_id = ?1 AND c.narrate = 1 AND s.status IN ('Pending', 'Stale') \
             ORDER BY s.idx LIMIT ?2",
            params![chapter_id, limit],
        )
    }

    /// 排队中的章，按 优先级降序、排队时间、章序。
    pub fn queued_job_chapters(&self) -> Result<Vec<i64>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT j.chapter_id FROM render_job j JOIN chapter c ON c.id = j.chapter_id \
             WHERE j.state = 'Queued' ORDER BY j.priority DESC, j.enqueued_at, c.idx",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 把章加入渲染队列（一个事务）。已在排队的章不重复加；这些章里失败的句子改回待合成。
    /// 返回新加入的章数。
    pub fn enqueue_chapters(&self, chapters: &[i64], priority: i32) -> Result<u32, ProjectError> {
        let now = now_millis();
        let tx = self.conn.unchecked_transaction()?;
        let mut added = 0u32;
        for &ch in chapters {
            let exists: bool = tx.query_row(
                "SELECT COUNT(*) > 0 FROM chapter WHERE id = ?1 AND book_id = ?2",
                params![ch, self.book_id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(ProjectError::Invalid(format!("找不到章（id {ch}）")));
            }
            tx.execute(
                "UPDATE segment SET status = 'Pending', error = NULL \
                 WHERE chapter_id = ?1 AND status = 'Failed'",
                [ch],
            )?;
            let queued: bool = tx.query_row(
                "SELECT COUNT(*) > 0 FROM render_job WHERE chapter_id = ?1 AND state = 'Queued'",
                [ch],
                |r| r.get(0),
            )?;
            if queued {
                continue;
            }
            tx.execute("DELETE FROM render_job WHERE chapter_id = ?1", [ch])?;
            tx.execute(
                "INSERT INTO render_job (chapter_id, priority, enqueued_at, state) \
                 VALUES (?1, ?2, ?3, 'Queued')",
                params![ch, priority, now],
            )?;
            added += 1;
        }
        tx.commit()?;
        Ok(added)
    }

    /// 卷里朗读的章，按章序。
    pub fn volume_chapter_ids(&self, volume_id: i64) -> Result<Vec<i64>, ProjectError> {
        self.chapter_ids("volume_id = ?1 AND narrate = 1", volume_id)
    }

    /// 全书朗读的章，按章序。
    pub fn book_chapter_ids(&self) -> Result<Vec<i64>, ProjectError> {
        self.chapter_ids("book_id = ?1 AND narrate = 1", self.book_id)
    }

    fn chapter_ids(&self, cond: &str, param: i64) -> Result<Vec<i64>, ProjectError> {
        let sql = format!("SELECT id FROM chapter WHERE {cond} ORDER BY idx");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([param], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 只改排队中的任务（已完成 / 已取消的不动）。
    pub fn set_job_state(&self, chapter_id: i64, state: JobState) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE render_job SET state = ?1 WHERE chapter_id = ?2 AND state = 'Queued'",
            params![state.as_str(), chapter_id],
        )?;
        Ok(())
    }

    /// 取消全部排队任务，返回取消的章数。
    pub fn cancel_all_jobs(&self) -> Result<u32, ProjectError> {
        let n = self.conn.execute(
            "UPDATE render_job SET state = 'Cancelled' WHERE state = 'Queued'",
            [],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 只在句子还存在且 rev 没变时改状态。返回是否改到了（false：句子被改过或删了，结果作废）。
    fn set_status(&self, id: i64, rev: i64, status: SegmentStatus) -> Result<bool, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET status = ?1 WHERE id = ?2 AND rev = ?3",
            params![status.as_str(), id, rev],
        )?;
        Ok(n > 0)
    }

    pub fn mark_rendering(&self, id: i64, rev: i64) -> Result<bool, ProjectError> {
        self.set_status(id, rev, SegmentStatus::Rendering)
    }

    pub fn mark_pending(&self, id: i64, rev: i64) -> Result<bool, ProjectError> {
        self.set_status(id, rev, SegmentStatus::Pending)
    }

    /// 一个语句写完键、模型、时长、状态和完成时间，并清掉之前的错误。
    /// 句子在合成期间被改过（rev 变了）或删掉时什么都不写，返回 false。
    pub fn mark_ready(&self, id: i64, rev: i64, info: &ReadyInfo) -> Result<bool, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET render_key = ?1, model_id = ?2, duration_ms = ?3, status = 'Ready', \
             rendered_at = ?4, error = NULL, model_profile = ?7 WHERE id = ?5 AND rev = ?6",
            params![
                info.render_key,
                info.model_id,
                info.duration_ms,
                now_secs(),
                id,
                rev,
                info.model_profile
            ],
        )?;
        Ok(n > 0)
    }

    pub fn mark_failed(&self, id: i64, rev: i64, error: &str) -> Result<bool, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET status = 'Failed', error = ?1 WHERE id = ?2 AND rev = ?3",
            params![error, id, rev],
        )?;
        Ok(n > 0)
    }

    /// “换一版”：nonce + 1、rev + 1、置 Stale、清错误。
    pub fn bump_nonce(&self, id: i64) -> Result<(), ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET nonce = nonce + 1, status = 'Stale', error = NULL, rev = rev + 1 \
             WHERE id = ?1",
            [id],
        )?;
        ensure_found(n)
    }

    /// 缓存命中时借用同一键的其他句子记录的模型。
    pub fn model_for_key(&self, key: &str) -> Result<Option<String>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT model_id FROM segment WHERE render_key = ?1 AND model_id IS NOT NULL LIMIT 1",
        )?;
        let mut rows = stmt.query([key])?;
        Ok(match rows.next()? {
            Some(r) => r.get(0)?,
            None => None,
        })
    }

    /// 用户换了模型档位：不是用这个档位合成的就绪句置 Stale（rev + 1）。返回句数。
    /// 按档位而不是实际模型比较：服务因内存回退到小模型时，档位不变就不重做，避免反复命中同一键。
    /// 停顿句、空白句没有缓存键，不受影响；v4 之前合成的句子没有档位，一律置过时。
    /// 云端合成的句子（档位 [`CLOUD_PROFILE_VOLC`]）与本机档位无关，不置过时、不重复付费。
    pub fn mark_stale_unless_profile(&self, model_profile: &str) -> Result<u32, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET status = 'Stale', rev = rev + 1 \
             WHERE status = 'Ready' AND render_key IS NOT NULL \
             AND (model_profile IS NULL OR (model_profile != ?1 AND model_profile != ?2))",
            params![model_profile, CLOUD_PROFILE_VOLC],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 被任何句子引用的缓存键（包括 Stale 句的旧键，改回原文时还能命中）。
    pub fn referenced_render_keys(&self) -> Result<HashSet<String>, ProjectError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT render_key FROM segment WHERE render_key IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
