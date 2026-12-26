// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章级进度：每章独立记录连续前缀和是否判完。判完的章只因正文、锁定句、朗读范围变化
//! 或用户主动重选而失效；没判完的章按批签名核对，从首个变化处重判。

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::casting_store::{EXPIRED, PLAN_VERSION, write_characters};
use crate::create::now_secs;
use crate::{DraftCharacter, Project, ProjectError};

/// 一章的锁定句身份（`?1` 为章 id）。
pub(crate) const LOCKS: &str = "SELECT json_group_array(json_array(id,character_id) ORDER BY idx)
    FROM segment WHERE chapter_id=?1 AND kind='Dialogue' AND speaker_locked=1";

const REBUILD_DRAFT_CHARACTERS: &str = "
CREATE TABLE casting_draft_character_new (
    chapter_id INTEGER NOT NULL DEFAULT 0,
    name TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]',
    gender TEXT NOT NULL,
    age TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    first_seen_segment INTEGER,
    merge_into_json TEXT NOT NULL DEFAULT '[]',
    person_id INTEGER,
    PRIMARY KEY(chapter_id, name)
);
INSERT INTO casting_draft_character_new
    SELECT coalesce((SELECT chapter_id FROM segment WHERE id=d.first_seen_segment), 0),
        name, aliases_json, gender, age, description, first_seen_segment, merge_into_json, NULL
    FROM casting_draft_character d;
DROP TABLE casting_draft_character;
ALTER TABLE casting_draft_character_new RENAME TO casting_draft_character;
";

/// 旧任务只有全书一条游标：待审核的章、游标之前的章都已判完；游标所在的章从头判。
const FINISHED_BEFORE: &str = "
SELECT DISTINCT b.chapter_id FROM casting_batch_plan b
    JOIN chapter c ON c.id=b.chapter_id
    JOIN casting_job j ON j.book_id=c.book_id
    LEFT JOIN chapter at ON at.id=j.cursor_chapter
WHERE j.plan_version=?1 AND b.chapter_id NOT IN (SELECT chapter_id FROM casting_redo_chapter)
    AND (j.state='PendingReview' OR c.idx<at.idx)";

pub(crate) fn migrate_v17(tx: &Connection) -> Result<(), ProjectError> {
    tx.execute_batch(include_str!("people.sql"))?;
    crate::schema::add_column(tx, "casting_draft", "person_id", "INTEGER")?;
    let rebuilt = tx
        .prepare(
            "SELECT 1 FROM pragma_table_info('casting_draft_character') WHERE name='chapter_id'",
        )?
        .exists([])?;
    if !rebuilt {
        tx.execute_batch(REBUILD_DRAFT_CHARACTERS)?;
    }
    let finished: Vec<i64> = tx
        .prepare(FINISHED_BEFORE)?
        .query_map([PLAN_VERSION], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for chapter in finished {
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO casting_chapter_done(chapter_id,epoch,locks)
                 SELECT ?1,casting_epoch,({LOCKS}) FROM chapter WHERE id=?1"
            ),
            [chapter],
        )?;
    }
    // 待审核的任务可能早于批清单，草稿原样保留；没跑完的只留判完的章。
    let unfinished = tx
        .prepare("SELECT 1 FROM casting_job WHERE state IN ('Running','Paused')")?
        .exists([])?;
    if unfinished {
        clear_unfinished(tx)?;
    }
    Ok(())
}

/// 撤下没判完的章的草稿、批清单和章内角色。
fn clear_unfinished(tx: &Connection) -> Result<(), ProjectError> {
    tx.execute_batch(
        "DELETE FROM casting_batch_plan WHERE chapter_id NOT IN
            (SELECT chapter_id FROM casting_chapter_done);
         DELETE FROM casting_draft WHERE segment_id NOT IN (SELECT s.id FROM segment s
            JOIN casting_chapter_done d ON d.chapter_id=s.chapter_id);",
    )?;
    // 旧任务的角色按首次出现记章，可能被后面判完的章引用，留到草稿全空时再清。
    tx.execute(
        "DELETE FROM casting_draft_character WHERE NOT EXISTS (SELECT 1 FROM casting_draft)
         OR (chapter_id<>0 AND chapter_id NOT IN (SELECT chapter_id FROM casting_chapter_done)
             AND name NOT IN (SELECT speaker_name FROM casting_draft WHERE speaker_name IS NOT NULL))",
        [],
    )?;
    Ok(())
}

/// 撤下一章的全部进度。
pub(crate) fn clear_chapter(tx: &Transaction<'_>, chapter: i64) -> Result<(), ProjectError> {
    for sql in [
        "DELETE FROM casting_chapter_done WHERE chapter_id=?1",
        "DELETE FROM casting_batch_plan WHERE chapter_id=?1",
        "DELETE FROM casting_draft WHERE segment_id IN (SELECT id FROM segment WHERE chapter_id=?1)",
        "DELETE FROM casting_draft_character WHERE chapter_id=?1 AND name NOT IN
            (SELECT speaker_name FROM casting_draft WHERE speaker_name IS NOT NULL)",
    ] {
        tx.execute(sql, [chapter])?;
    }
    Ok(())
}

impl Project {
    /// 已存下的批数（全书）。
    pub fn casting_plan_len(&self) -> Result<u32, ProjectError> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM casting_batch_plan", [], |r| r.get(0))?)
    }

    /// 一章已存下的批数。
    pub fn casting_chapter_plan_len(&self, chapter: i64) -> Result<u32, ProjectError> {
        Ok(self
            .conn
            .prepare_cached("SELECT count(*) FROM casting_batch_plan WHERE chapter_id=?1")?
            .query_row([chapter], |r| r.get(0))?)
    }

    pub fn casting_checkpoint(
        &self,
        chapter: i64,
        batch: u32,
    ) -> Result<Option<(String, String)>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT signature,resume_json FROM casting_batch_plan
            WHERE chapter_id=?1 AND batch_no=?2",
            )?
            .query_row(params![chapter, batch], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// 这一章只留前 `keep` 批，章内角色换成重放得到的 `characters`。保留两步内容缓存。
    pub fn rewind_casting_chapter(
        &self,
        scope: &str,
        chapter: i64,
        keep: u32,
        characters: &[DraftCharacter],
    ) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        for sql in [
            "DELETE FROM casting_batch_plan WHERE chapter_id=?1 AND batch_no>=?2",
            "DELETE FROM casting_draft WHERE batch_no>=?2 AND segment_id IN
                (SELECT id FROM segment WHERE chapter_id=?1)",
        ] {
            tx.execute(sql, params![chapter, keep])?;
        }
        for sql in [
            "DELETE FROM casting_draft_character WHERE chapter_id=?1",
            "DELETE FROM casting_chapter_done WHERE chapter_id=?1",
        ] {
            tx.execute(sql, [chapter])?;
        }
        write_characters(&tx, chapter, characters)?;
        let n = tx.execute(
            "UPDATE casting_job SET cursor_chapter=?1,cursor_batch=?2,updated_at=?3
             WHERE book_id=?4 AND plan_version=?5 AND state='Running' AND scope=?6",
            params![chapter, keep, now_secs(), self.book_id, PLAN_VERSION, scope],
        )?;
        if n != 1 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        tx.commit()?;
        Ok(())
    }

    /// 换模型或分批参数时只撤下没判完的章；`rerun` 时只撤下指定的章。
    pub fn replace_casting_plan(
        &self,
        old_scope: &str,
        new_scope: &str,
        rerun: Option<i64>,
    ) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE casting_job SET scope=?1,state='Running',error=NULL,updated_at=?2,
                cursor_chapter=NULL,cursor_batch=0
             WHERE book_id=?3 AND scope=?4 AND plan_version=?5
             AND state IN ('Running','Paused','PendingReview')",
            params![new_scope, now_secs(), self.book_id, old_scope, PLAN_VERSION],
        )?;
        if n != 1 {
            return Err(ProjectError::Invalid(EXPIRED.into()));
        }
        match rerun {
            Some(chapter) => clear_chapter(&tx, chapter)?,
            None => clear_unfinished(&tx)?,
        }
        tx.commit()?;
        Ok(())
    }

    /// 这一章已判完，且正文和锁定句都没再变过。
    pub fn casting_chapter_finished(&self, chapter: i64) -> Result<bool, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM casting_chapter_done d JOIN chapter c ON c.id=d.chapter_id
                 WHERE d.chapter_id=?1 AND d.epoch=c.casting_epoch AND d.locks=({LOCKS}))"
            ))?
            .query_row([chapter], |r| r.get(0))?)
    }

    /// 一章判完，同时清掉它的补跑标记。`false` 表示期间正文或锁定句又变过。
    pub fn finish_casting_chapter(
        &self,
        chapter: i64,
        epoch: i64,
        locks: &str,
    ) -> Result<bool, ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.chapter_casting_epoch(chapter)? != epoch || self.casting_locks(chapter)? != locks {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM casting_redo_chapter WHERE chapter_id=?1",
            [chapter],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO casting_chapter_done(chapter_id,epoch,locks) VALUES(?1,?2,?3)",
            params![chapter, epoch, locks],
        )?;
        tx.commit()?;
        Ok(true)
    }
}
