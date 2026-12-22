// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务与草稿（设计 §3.4）：任务行（每本书至多一个）、每句的草稿、草稿角色表。
//! 草稿在审核应用后清空；句子被删除时草稿级联删除。
//! 编辑只让所在章失效（章版本号 + 待补跑标记），其余章的草稿和进度照常可用。

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::casting_invalidate::scope_contains;
pub(crate) use crate::casting_invalidate::{ChapterChange, note_chapter_change};
use crate::create::now_secs;
use crate::{AgeGroup, CastingState, Emotion, Gender, Project, ProjectError};

/// 版本随计划持久化。0 表示整份计划作废（项目升级前的任务、范围记录损坏），
/// 即使改回原文也不能复用旧句子 ID。日常编辑只按章失效，见 [`note_chapter_change`]。
pub(crate) const PLAN_VERSION: i64 = 1;
const CACHE_LIFETIME: i64 = 30 * 24 * 60 * 60;
/// 任务被放弃、或整份计划作废后，迟到的写回统一用这句报错。
pub(crate) const EXPIRED: &str = "选角任务已失效或已被放弃，请放弃任务后重新选角";
/// v9 迁移时作废旧任务：旧任务没记录期间是否编辑过正文，草稿不可信。
pub(crate) const UPGRADE_EXPIRED: &str = "项目升级后，旧的选角草稿已失效，请放弃任务后重新选角";
/// 范围记录损坏，无法判断编辑落在哪些章，只能整份作废。
pub(crate) const CORRUPT_EXPIRED: &str = "选角任务的范围记录损坏，请放弃任务后重新选角";

/// 整份计划作废：保留可放弃的暂停任务，阻止仍在运行的线程写回或推进游标。
pub(crate) fn expire_plan(tx: &Transaction<'_>, reason: &str) -> Result<(), ProjectError> {
    let changed = tx.execute(
        "UPDATE casting_job SET plan_version = 0, state = 'Paused', error = ?1, \
         cursor_chapter = NULL, cursor_batch = 0, updated_at = ?2 WHERE state <> 'Idle'",
        params![reason, now_secs()],
    )?;
    if changed != 0 {
        tx.execute("DELETE FROM casting_draft", [])?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
    }
    Ok(())
}

/// 任务先后用过的引擎标签之间的连接符（续跑换了模型时出现）。
pub const ENGINE_SEPARATOR: &str = " ＋ ";

/// 一批结果的落点。`epoch` 是读这一章正文时的选角版本号（[`Project::chapter_casting_epoch`]），
/// 写回时不一致就整批拒绝。`next_batch` 为空表示整章补跑，不推进主游标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchTarget {
    pub chapter_id: i64,
    pub epoch: i64,
    pub next_batch: Option<u32>,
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
    /// 下一批在该章里的序号。待审核后补跑时用 u32::MAX 表示主流程已到书末。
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

fn epoch_matches(tx: &Transaction<'_>, chapter: i64, epoch: i64) -> Result<bool, ProjectError> {
    let now = tx
        .query_row(
            "SELECT casting_epoch FROM chapter WHERE id = ?1",
            [chapter],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    Ok(now == Some(epoch))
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

fn write_characters(
    tx: &Transaction<'_>,
    characters: &[DraftCharacter],
) -> Result<(), ProjectError> {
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
    Ok(())
}

impl Project {
    /// 签名只在当前项目内查找，时间倒退或过期都按未命中处理。
    pub fn casting_cached_result(
        &self,
        stage: &str,
        key: &str,
    ) -> Result<Option<(String, String)>, ProjectError> {
        let now = now_secs();
        Ok(self.conn.prepare_cached(
            "SELECT response, checksum FROM casting_result_cache WHERE stage=?1 AND signature=?2
             AND saved_at BETWEEN ?3 AND ?4"
        )?.query_row(params![stage,key,now-CACHE_LIFETIME,now], |r| Ok((r.get(0)?,r.get(1)?))).optional()?)
    }

    /// 第一步通过本地校验后独立提交，第二步断线也能继续。
    pub fn cache_casting_result(
        &self,
        stage: &str,
        key: &str,
        response: &str,
        checksum: &str,
    ) -> Result<(), ProjectError> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO casting_result_cache
            (stage, signature, response, checksum, saved_at) VALUES (?1,?2,?3,?4,?5)",
            )?
            .execute(params![stage, key, response, checksum, now_secs()])?;
        Ok(())
    }

    /// 只按章读身份。文本版本用于核对落点，重算请求按原文和上下文判定。
    pub fn casting_text_ids(
        &self,
        chapter: i64,
    ) -> Result<std::collections::HashMap<i64, String>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id,json_array(text_uid,para_uid,text_version)
            FROM segment WHERE chapter_id=?1 AND kind IN ('Dialogue','Narration')",
        )?;
        Ok(stmt
            .query_map([chapter], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// 直接核对当前锁定身份，覆盖仅锁定但未改变正文的编辑。
    pub fn casting_locks(&self, chapter: i64) -> Result<String, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT json_group_array(json_array(id,character_id) ORDER BY idx)
            FROM segment WHERE chapter_id=?1 AND kind='Dialogue' AND speaker_locked=1",
            )?
            .query_row([chapter], |r| r.get(0))?)
    }

    /// 启动只统计台词行的批数估计。进入各章后用实际分批数校正。
    pub fn casting_dialogue_counts(
        &self,
    ) -> Result<std::collections::HashMap<i64, u32>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT chapter_id,count(*) FROM segment WHERE kind='Dialogue' GROUP BY chapter_id",
        )?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    pub fn casting_plan_len(&self) -> Result<u32, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT coalesce(max(ordinal)+1,0) FROM casting_batch_plan",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn casting_checkpoint(
        &self,
        ordinal: u32,
        chapter: i64,
        batch: u32,
    ) -> Result<Option<(String, String)>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT signature,resume_json FROM casting_batch_plan
            WHERE ordinal=?1 AND chapter_id=?2 AND batch_no=?3",
            )?
            .query_row(params![ordinal, chapter, batch], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// 首个不匹配处一次撤下后缀，保留两步内容缓存。游标始终指向已经核验的连续前缀。
    pub fn rewind_casting(
        &self,
        scope: &str,
        keep: u32,
        characters: &[DraftCharacter],
    ) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM casting_batch_plan WHERE ordinal>=?1", [keep])?;
        tx.execute(
            "DELETE FROM casting_draft AS d WHERE NOT EXISTS (
            SELECT 1 FROM segment s JOIN casting_batch_plan b ON b.chapter_id=s.chapter_id
            AND b.batch_no=d.batch_no WHERE s.id=d.segment_id)",
            [],
        )?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
        write_characters(&tx, characters)?;
        let n=tx.execute("UPDATE casting_job SET
            cursor_chapter=(SELECT chapter_id FROM casting_batch_plan ORDER BY ordinal DESC LIMIT 1),
            cursor_batch=coalesce((SELECT batch_no+1 FROM casting_batch_plan ORDER BY ordinal DESC LIMIT 1),0),
            updated_at=?1 WHERE book_id=?2 AND plan_version=?3 AND state='Running' AND scope=?4",
            params![now_secs(),self.book_id,PLAN_VERSION,scope])?;
        if n != 1 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        tx.commit()?;
        Ok(())
    }

    /// 整体换参数时同步撤下旧进度。局部重跑保留清单，由任务逐批核验到首个变化处。
    pub fn replace_casting_plan(
        &self,
        old_scope: &str,
        new_scope: &str,
        local_rerun: bool,
    ) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE casting_job SET scope=?1,
            cursor_chapter=CASE WHEN ?6 THEN cursor_chapter END,
            cursor_batch=CASE WHEN ?6 THEN cursor_batch ELSE 0 END,
            state='Running',error=NULL,updated_at=?2 WHERE book_id=?3 AND scope=?4 AND plan_version=?5
            AND state IN ('Running','Paused','PendingReview')",
            params![new_scope, now_secs(), self.book_id, old_scope, PLAN_VERSION, local_rerun],
        )?;
        if n != 1 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        if !local_rerun {
            tx.execute("DELETE FROM casting_batch_plan", [])?;
            tx.execute("DELETE FROM casting_draft", [])?;
            tx.execute("DELETE FROM casting_draft_character", [])?;
        }
        tx.commit()?;
        Ok(())
    }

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
        tx.execute("DELETE FROM casting_redo_chapter", [])?;
        tx.execute("DELETE FROM casting_batch_plan", [])?;
        let now = now_secs();
        tx.execute(
            "DELETE FROM casting_result_cache WHERE saved_at < ?1 OR saved_at > ?2",
            params![now - CACHE_LIFETIME, now],
        )?;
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

    /// 续跑时记下本次引擎。与任务已用过的引擎都不同时追加到标签里（用 [`ENGINE_SEPARATOR`] 连接），
    /// 界面据此提示“草稿来自不止一个模型”。返回任务现在是否混用了多个引擎。
    pub fn record_casting_engine(&self, label: &str) -> Result<bool, ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let engine: String = tx
            .query_row(
                "SELECT engine FROM casting_job WHERE book_id = ?1 AND plan_version = ?2",
                params![self.book_id, PLAN_VERSION],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| ProjectError::Invalid(EXPIRED.into()))?;
        let label = label.trim();
        if label.is_empty() || engine.split(ENGINE_SEPARATOR).any(|e| e == label) {
            return Ok(engine.contains(ENGINE_SEPARATOR));
        }
        tx.execute(
            "UPDATE casting_job SET engine = ?1, updated_at = ?2 WHERE book_id = ?3",
            params![
                format!("{engine}{ENGINE_SEPARATOR}{label}"),
                now_secs(),
                self.book_id
            ],
        )?;
        tx.commit()?;
        Ok(true)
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

    /// 每次发正文前和写回前，在同一快照里核对运行中的计划、章版本及当前范围。
    /// 朗读开关和正文修改都会在编辑事务里递增版本，校验之后的改动由写回事务再次拦截。
    pub fn casting_batch_is_current(
        &self,
        at: BatchTarget,
        scope_json: &str,
    ) -> Result<bool, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let running: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM casting_job WHERE book_id = ?1 AND plan_version = ?2 \
             AND state = 'Running' AND scope = ?3)",
            params![self.book_id, PLAN_VERSION, scope_json],
            |r| r.get(0),
        )?;
        if !running {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        if !epoch_matches(&tx, at.chapter_id, at.epoch)? {
            return Ok(false);
        }
        scope_contains(&tx, scope_json, at.chapter_id, ChapterChange::Text)?
            .ok_or_else(|| ProjectError::Invalid(CORRUPT_EXPIRED.into()))
    }

    /// 只有本轮范围仍有效、没有任何待补跑章时才转入待审核。检查和状态切换共用写锁。
    pub fn finish_casting_if_current(
        &self,
        scope_json: &str,
        book_chapters: Option<&[i64]>,
    ) -> Result<bool, ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if let Some(expected) = book_chapters {
            let mut stmt =
                tx.prepare("SELECT id FROM chapter WHERE book_id = ?1 AND narrate ORDER BY idx")?;
            let current = stmt.query_map([self.book_id], |r| r.get::<_, i64>(0))?;
            if current.collect::<Result<Vec<_>, _>>()? != expected {
                return Ok(false);
            }
        }
        if tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM casting_redo_chapter)",
            [],
            |r| r.get(0),
        )? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE casting_job SET state = 'PendingReview', error = NULL, updated_at = ?1 \
             WHERE book_id = ?2 AND plan_version = ?3 AND state = 'Running' AND scope = ?4",
            params![now_secs(), self.book_id, PLAN_VERSION, scope_json],
        )?;
        if changed == 0 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        tx.commit()?;
        Ok(true)
    }

    /// 存一批的结果并推进游标（一个事务）。同一句、同名角色覆盖旧值。
    /// 返回 `false` 表示这一章在读取正文后变过（改了正文或朗读开关），整批丢弃、什么都不写，
    /// 调用方应按新正文重新分批。任务已失效或不在运行时返回错误。
    pub fn save_casting_batch(
        &self,
        lines: &[DraftLine],
        characters: &[DraftCharacter],
        at: BatchTarget,
    ) -> Result<bool, ProjectError> {
        self.save_signed_casting_batch(lines, characters, at, None)
    }

    /// 清单、草稿、增量角色与游标共用一个事务。签名参数依次为计划、锁定版本、序号、摘要、恢复数据。
    pub fn save_signed_casting_batch(
        &self,
        lines: &[DraftLine],
        characters: &[DraftCharacter],
        at: BatchTarget,
        checkpoint: Option<(&str, &str, u32, &str, &str)>,
    ) -> Result<bool, ProjectError> {
        // 先取得写锁再核对计划和章版本，避免编辑与在飞请求在检查和落库之间交错。
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let running = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM casting_job WHERE book_id = ?1 AND plan_version = ?2 \
             AND state = 'Running')",
            params![self.book_id, PLAN_VERSION],
            |r| r.get::<_, bool>(0),
        )?;
        if !running {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        if !epoch_matches(&tx, at.chapter_id, at.epoch)? {
            return Ok(false);
        }
        if let Some((scope, locks, ordinal, signature, resume)) = checkpoint {
            let batch = at
                .next_batch
                .and_then(|n| n.checked_sub(1))
                .ok_or_else(|| ProjectError::Invalid(EXPIRED.into()))?;
            if self.casting_locks(at.chapter_id)? != locks {
                return Ok(false);
            }
            if !tx
                .prepare_cached("SELECT 1 FROM casting_job WHERE book_id=?1 AND scope=?2")?
                .exists(params![self.book_id, scope])?
                || self.casting_plan_len()? != ordinal
            {
                return Err(ProjectError::Invalid(EXPIRED.into()));
            }
            tx.execute(
                "INSERT INTO casting_batch_plan(ordinal,chapter_id,batch_no,signature,resume_json)
                VALUES(?1,?2,?3,?4,?5)",
                params![ordinal, at.chapter_id, batch, signature, resume],
            )?;
        }
        if let Some(next) = at.next_batch {
            tx.execute(
                "UPDATE casting_job SET cursor_chapter = ?1, cursor_batch = ?2, updated_at = ?3 \
                 WHERE book_id = ?4",
                params![at.chapter_id, next, now_secs(), self.book_id],
            )?;
        }
        {
            // 只写这一章里仍未锁定的台词
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO casting_draft (segment_id, speaker_name, emotion, intensity, \
                 confidence, rule_candidate, batch_no) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE EXISTS \
                 (SELECT 1 FROM segment WHERE id = ?1 AND chapter_id = ?8 AND speaker_locked = 0 \
                 AND kind = 'Dialogue')",
            )?;
            for l in lines {
                let written = ins.execute(params![
                    l.segment_id,
                    l.speaker_name,
                    l.emotion.as_str(),
                    f64::from(l.intensity),
                    f64::from(l.confidence),
                    l.rule_candidate,
                    l.batch_no,
                    at.chapter_id
                ])?;
                if checkpoint.is_some() && written != 1 {
                    return Ok(false);
                }
            }
            write_characters(&tx, characters)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// 章的选角版本号：读正文前先取，写回时据此判断正文是否变过。
    pub fn chapter_casting_epoch(&self, chapter_id: i64) -> Result<i64, ProjectError> {
        self.conn
            .query_row(
                "SELECT casting_epoch FROM chapter WHERE id = ?1 AND book_id = ?2",
                params![chapter_id, self.book_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| ProjectError::Invalid("找不到对应的章".into()))
    }

    /// 已跑过却被改动（或新打开朗读）、需要按新正文整章重选的章，按书中顺序。
    /// 待审核时有这些章就需要先补跑，完成后再统一应用。
    pub fn casting_redo_chapters(&self) -> Result<Vec<i64>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT r.chapter_id FROM casting_redo_chapter r JOIN chapter c ON c.id = r.chapter_id \
             WHERE c.book_id = ?1 ORDER BY c.idx",
        )?;
        let rows = stmt.query_map([self.book_id], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 一章补跑完：版本号仍是开跑时的才清掉补跑标记。返回是否清掉；`false` 表示期间又改过，需要再跑。
    pub fn finish_casting_redo(&self, chapter_id: i64, epoch: i64) -> Result<bool, ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if !epoch_matches(&tx, chapter_id, epoch)? {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM casting_redo_chapter WHERE chapter_id = ?1",
            [chapter_id],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// 放弃选角：删任务行、草稿、草稿角色和补跑标记。
    pub fn discard_casting(&self) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        clear_casting(&tx, self.book_id)?;
        tx.commit()?;
        Ok(())
    }
}

/// 删任务行、草稿、草稿角色和补跑标记（放弃或应用后）。
pub(crate) fn clear_casting(tx: &Transaction<'_>, book_id: i64) -> Result<(), ProjectError> {
    tx.execute("DELETE FROM casting_job WHERE book_id = ?1", [book_id])?;
    tx.execute("DELETE FROM casting_batch_plan", [])?;
    tx.execute("DELETE FROM casting_draft", [])?;
    tx.execute("DELETE FROM casting_draft_character", [])?;
    tx.execute("DELETE FROM casting_redo_chapter", [])?;
    Ok(())
}
