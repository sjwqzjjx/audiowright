// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务与草稿（设计 §3.4）：任务行（每本书至多一个）、每句的草稿、草稿角色表。
//! 草稿在审核应用后清空；句子被删除时草稿级联删除。

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::create::now_secs;
use crate::{AgeGroup, CastingState, Emotion, Gender, Project, ProjectError};

/// 版本随计划持久化。0 表示输入已改变，即使改回原文也不能复用旧句子 ID。
pub(crate) const PLAN_VERSION: i64 = 1;
pub(crate) const EXPIRED: &str =
    "选角计划已失效，正文、朗读范围或项目版本已变化，请放弃任务后重新选角";

/// 每个项目只有一本书。保留可放弃的暂停任务，阻止仍在运行的线程写回或推进游标。
pub(crate) fn expire_plan(tx: &Transaction<'_>) -> Result<(), ProjectError> {
    let changed = tx.execute(
        "UPDATE casting_job SET plan_version = 0, state = 'Paused', error = ?1, \
         cursor_chapter = NULL, cursor_batch = 0, updated_at = ?2 WHERE state <> 'Idle'",
        params![EXPIRED, now_secs()],
    )?;
    if changed != 0 {
        tx.execute("DELETE FROM casting_draft", [])?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
    }
    Ok(())
}

/// 与编辑共用事务。整书只选朗读章，指定章节按显式列表选取，范围损坏时保守失效。
pub(crate) fn invalidate_if_affected(
    tx: &Transaction<'_>,
    chapter: i64,
    narrate_changed: bool,
) -> Result<(), ProjectError> {
    let scope: Option<String> = tx
        .query_row(
            "SELECT scope FROM casting_job WHERE plan_version = ?1 AND state <> 'Idle'",
            [PLAN_VERSION],
            |r| r.get(0),
        )
        .optional()?;
    let Some(scope) = scope else { return Ok(()) };
    let scope = serde_json::from_str::<serde_json::Value>(&scope).unwrap_or_default();
    // 新计划把原范围和分批参数一起保存，旧任务仍可直接存 "Book" 或 {"Chapters":[…]}。
    let scope = scope.get("scope").unwrap_or(&scope);
    let affected = if scope == "Book" {
        narrate_changed
            || tx.query_row(
                "SELECT narrate FROM chapter WHERE id = ?1",
                [chapter],
                |r| r.get::<_, bool>(0),
            )?
    } else if let Some(ids) = scope.get("Chapters").and_then(|v| v.as_array()) {
        ids.iter()
            .any(|id| id.as_i64().is_none_or(|id| id == chapter))
    } else {
        true
    };
    if affected {
        expire_plan(tx)?;
    }
    Ok(())
}

/// 选角任务的持久状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastingJobRow {
    pub state: CastingState,
    /// 引擎标签（界面显示用，例如 "openai:模型名" / "local:4b"）。
    pub engine: String,
    /// 范围与分批参数（JSON，由 aw-casting 解释；旧任务仅含范围）。
    pub scope_json: String,
    /// 下一批所在的章；还没跑完第一批时为空。
    pub cursor_chapter: Option<i64>,
    /// 下一批在该章里的序号。
    pub cursor_batch: u32,
    pub error: Option<String>,
    pub started_at: i64,
    pub updated_at: i64,
}

/// 一句的选角草稿。`speaker_name` 为空表示 LLM 判为“未知”。
#[derive(Debug, Clone, PartialEq)]
pub struct DraftLine {
    pub segment_id: i64,
    pub speaker_name: Option<String>,
    pub emotion: Emotion,
    pub intensity: f32,
    pub confidence: f32,
    pub rule_candidate: Option<String>,
    pub batch_no: u32,
}

/// 选角过程中累积的角色。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftCharacter {
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub first_seen_segment: Option<i64>,
    /// LLM 给出的“互为别名”：建议把这个角色并进这些角色（名字）。
    pub merge_into: Vec<String>,
}

pub(crate) fn aliases_to_json(aliases: &[String]) -> String {
    serde_json::to_string(aliases).unwrap_or_else(|_| "[]".into())
}

pub(crate) fn aliases_from_json(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn job_from_row(r: &Row<'_>) -> rusqlite::Result<(CastingJobRow, String)> {
    let job = CastingJobRow {
        state: CastingState::Idle,
        engine: r.get(1)?,
        scope_json: r.get(2)?,
        cursor_chapter: r.get(3)?,
        cursor_batch: r.get(4)?,
        error: r.get(5)?,
        started_at: r.get(6)?,
        updated_at: r.get(7)?,
    };
    Ok((job, r.get(0)?))
}

impl Project {
    pub fn casting_job(&self) -> Result<Option<CastingJobRow>, ProjectError> {
        let row = self
            .conn
            .query_row(
                "SELECT state, engine, scope, cursor_chapter, cursor_batch, error, started_at, \
                 updated_at FROM casting_job WHERE book_id = ?1",
                [self.book_id],
                job_from_row,
            )
            .optional()?;
        row.map(|(job, state)| {
            Ok(CastingJobRow {
                state: CastingState::parse(&state)?,
                ..job
            })
        })
        .transpose()
    }

    /// 新建任务（状态 Running）。已有未结束的任务时返回 `Busy`。
    pub fn create_casting_job(&self, engine: &str, scope_json: &str) -> Result<(), ProjectError> {
        if let Some(job) = self.casting_job()?
            && job.state != CastingState::Idle
        {
            return Err(ProjectError::Busy(
                "这本书已经有一个选角任务，请先完成、应用或放弃它".into(),
            ));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM casting_job WHERE book_id = ?1", [self.book_id])?;
        tx.execute("DELETE FROM casting_draft", [])?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
        let now = now_secs();
        tx.execute(
            "INSERT INTO casting_job (book_id, state, engine, scope, started_at, updated_at, plan_version) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
            params![
                self.book_id,
                CastingState::Running.as_str(),
                engine,
                scope_json,
                now,
                PLAN_VERSION
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 旧任务尚未保存第一批时，补录分批参数并恢复运行。期间若编辑过正文则拒绝恢复。
    pub fn resume_unstarted_casting_job(
        &self,
        old_scope: &str,
        plan: &str,
    ) -> Result<(), ProjectError> {
        let n = self.conn.execute(
            "UPDATE casting_job SET scope = ?1, state = 'Running', error = NULL, updated_at = ?2 \
             WHERE book_id = ?3 AND plan_version = ?4 AND scope = ?5 \
             AND state IN ('Running', 'Paused') AND cursor_chapter IS NULL AND cursor_batch = 0 \
             AND NOT EXISTS (SELECT 1 FROM casting_draft) \
             AND NOT EXISTS (SELECT 1 FROM casting_draft_character)",
            params![plan, now_secs(), self.book_id, PLAN_VERSION, old_scope],
        )?;
        if n == 0 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        Ok(())
    }

    /// 改任务状态；`cursor` 为空时保持原游标。`error` 原样写入（None 清空）。
    pub fn update_casting_job(
        &self,
        state: CastingState,
        cursor: Option<(i64, u32)>,
        error: Option<&str>,
    ) -> Result<(), ProjectError> {
        let n = match cursor {
            Some((ch, batch)) => self.conn.execute(
                "UPDATE casting_job SET state = ?1, error = ?2, updated_at = ?3, \
                 cursor_chapter = ?4, cursor_batch = ?5 WHERE book_id = ?6 AND plan_version = ?7",
                params![
                    state.as_str(),
                    error,
                    now_secs(),
                    ch,
                    batch,
                    self.book_id,
                    PLAN_VERSION
                ],
            )?,
            None => self.conn.execute(
                "UPDATE casting_job SET state = ?1, error = ?2, updated_at = ?3 \
                 WHERE book_id = ?4 AND plan_version = ?5",
                params![
                    state.as_str(),
                    error,
                    now_secs(),
                    self.book_id,
                    PLAN_VERSION
                ],
            )?,
        };
        if n == 0 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        Ok(())
    }

    /// 存一批的结果并推进游标（一个事务）。同一句、同名角色覆盖旧值。
    pub fn save_casting_batch(
        &self,
        lines: &[DraftLine],
        characters: &[DraftCharacter],
        cursor: (i64, u32),
    ) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        // 先取得写锁并核对计划，避免编辑与在飞请求在检查和落库之间交错。
        let changed = tx.execute(
            "UPDATE casting_job SET cursor_chapter = ?1, cursor_batch = ?2, updated_at = ?3 \
             WHERE book_id = ?4 AND plan_version = ?5 AND state = 'Running'",
            params![cursor.0, cursor.1, now_secs(), self.book_id, PLAN_VERSION],
        )?;
        if changed == 0 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        {
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO casting_draft (segment_id, speaker_name, emotion, intensity, \
                 confidence, rule_candidate, batch_no) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE EXISTS \
                 (SELECT 1 FROM segment WHERE id = ?1 AND speaker_locked = 0 AND kind = 'Dialogue')",
            )?;
            for l in lines {
                ins.execute(params![
                    l.segment_id,
                    l.speaker_name,
                    l.emotion.as_str(),
                    f64::from(l.intensity),
                    f64::from(l.confidence),
                    l.rule_candidate,
                    l.batch_no
                ])?;
            }
            let mut ch = tx.prepare_cached(
                "INSERT OR REPLACE INTO casting_draft_character \
                 (name, aliases_json, gender, age, description, first_seen_segment, \
                 merge_into_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for c in characters {
                ch.execute(params![
                    c.name,
                    aliases_to_json(&c.aliases),
                    c.gender.as_str(),
                    c.age.as_str(),
                    c.description,
                    c.first_seen_segment,
                    aliases_to_json(&c.merge_into)
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn casting_drafts(&self) -> Result<Vec<DraftLine>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT d.segment_id, d.speaker_name, d.emotion, d.intensity, d.confidence, d.rule_candidate, \
             d.batch_no FROM casting_draft d JOIN segment s ON s.id = d.segment_id \
             WHERE s.speaker_locked = 0 AND s.kind = 'Dialogue' ORDER BY d.segment_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, u32>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (
                segment_id,
                speaker_name,
                emotion,
                intensity,
                confidence,
                rule_candidate,
                batch_no,
            ) = row?;
            Ok(DraftLine {
                segment_id,
                speaker_name,
                emotion: Emotion::parse(&emotion)?,
                intensity: intensity as f32,
                confidence: confidence as f32,
                rule_candidate,
                batch_no,
            })
        })
        .collect()
    }

    pub fn casting_draft_characters(&self) -> Result<Vec<DraftCharacter>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT name, aliases_json, gender, age, description, first_seen_segment, \
             merge_into_json FROM casting_draft_character ORDER BY COALESCE(first_seen_segment, 0), name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (name, aliases, gender, age, description, first_seen_segment, merge_into) = row?;
            Ok(DraftCharacter {
                name,
                aliases: aliases_from_json(&aliases),
                gender: Gender::parse(&gender)?,
                age: AgeGroup::parse(&age)?,
                description,
                first_seen_segment,
                merge_into: aliases_from_json(&merge_into),
            })
        })
        .collect()
    }

    /// 放弃选角：删任务行、草稿和草稿角色。
    pub fn discard_casting(&self) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM casting_job WHERE book_id = ?1", [self.book_id])?;
        tx.execute("DELETE FROM casting_draft", [])?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
        tx.commit()?;
        Ok(())
    }
}
