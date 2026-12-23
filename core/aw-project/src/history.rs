// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 在写连接内仅捕获本次编辑涉及的行。撤销不回滚计费、授权、任务、缓存清理和渲染进度。
use crate::{
    Project, ProjectError,
    casting_store::{ChapterChange, note_chapter_change},
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub struct EditStatus {
    pub revision: i64,
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// 最近一步因改动太多没能记入历史时的说明；之后记入新的一步或撤销 / 重做后清空。
    pub notice: Option<String>,
}

pub struct TextIdentity {
    pub uid: String,
    pub paragraph: String,
    pub version: i64,
    pub speaker_source: String,
    pub emotion_source: String,
    pub emotion_locked: bool,
    pub performance: String,
}

// 表名、列名只来自此白名单。项目文件中的日志数据只作为绑定值。
const TABLES: &[(&str, &str)] = &[
    (
        "segment",
        "chapter_id,idx,para_idx,kind,text_raw,text_spoken,spoken_override,lang,character_id,pause_ms,render_key,status,confidence,normalizer_version,nonce,model_id,duration_ms,error,rendered_at,rev,model_profile,emotion,intensity,speaker_locked,voice_override,text_uid,para_uid,text_version,emotion_locked,performance,base_intensity,speaker_source,emotion_source",
    ),
    (
        "character",
        "book_id,name,voice_id,line_count,aliases_json,gender,age,description,is_narrator",
    ),
    ("chapter", "title,char_count,est_duration_ms"),
    ("book", "narration_mode,default_voice_id"),
    ("lexicon", "book_id,term,reading"),
    ("voice_rule", "character_id,term,reading"),
    ("mix_event", "chapter_id,start_uid,end_uid,config"),
    ("scene", "chapter_id,start_uid,place,moment,people,locked"),
    (
        "anchor",
        "chapter_id,name,start_uid,end_uid,start_offset,end_offset,degraded",
    ),
];

/// 句子的渲染结果列：撤销 / 重做时作为一组整体恢复（或整体保留），不逐列比对。
const RENDER_GROUP: &[&str] = &[
    "render_key",
    "status",
    "model_id",
    "duration_ms",
    "error",
    "rendered_at",
    "model_profile",
];

/// 历史最多保留的步数。
const HISTORY_MAX_STEPS: i64 = 100;
/// 历史最多占用的字节数（各步前后差异 JSON 之和）。单步超过它时这一步不可撤销。
const HISTORY_MAX_BYTES: i64 = 64 * 1024 * 1024;

thread_local! {
    static BYTE_LIMIT_OVERRIDE: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// 仅供测试：在当前线程临时改历史字节上限（`None` 恢复默认）。
#[doc(hidden)]
pub fn override_history_byte_limit(limit: Option<i64>) {
    BYTE_LIMIT_OVERRIDE.with(|c| c.set(limit));
}

fn history_byte_limit() -> i64 {
    BYTE_LIMIT_OVERRIDE
        .with(|c| c.get())
        .unwrap_or(HISTORY_MAX_BYTES)
}

/// 修改行只记变化的列（加上定位用的 chapter_id）；句子的 rev 变了时（内容失效）
/// 渲染结果列和 rev 整组记下，撤销时才能整体恢复旧音频或旧的待合成状态。
fn update_snapshot(table: &str, cols: &str, side: &str) -> String {
    let all = cols
        .split(',')
        .map(|c| format!("'{c}',{side}.{c}"))
        .collect::<Vec<_>>()
        .join(",");
    let removals = cols
        .split(',')
        .filter(|c| *c != "chapter_id")
        .map(|c| {
            let unchanged = if table == "segment" && (c == "rev" || RENDER_GROUP.contains(&c)) {
                format!("OLD.{c} IS NEW.{c} AND OLD.rev IS NEW.rev")
            } else {
                format!("OLD.{c} IS NEW.{c}")
            };
            format!("CASE WHEN {unchanged} THEN '$.{c}' ELSE '$._' END")
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("json_remove(json_object({all}),{removals})")
}

/// 撤销 / 重做修改行的语句。普通列只在当前值仍等于该步“另一侧”的值时回写；
/// 被历史之外的写入（换本机声音、换一版、换档位、渲染）改过的列视为冲突，保留当前值。
/// `restore_audio` 时渲染结果列整组按目标侧写回（随后交给渲染器复核缓存键）；rev 从不回写。
fn replay_update_sql(table: &str, cols: &str, restore_audio: bool) -> String {
    let assignments = cols
        .split(',')
        .filter_map(|c| {
            let segment = table == "segment";
            if segment && c == "rev" {
                return None;
            }
            let present = format!("json_type(?2,'$.{c}') IS NOT NULL");
            if segment && RENDER_GROUP.contains(&c) {
                return restore_audio.then(|| {
                    format!("{c}=CASE WHEN {present} THEN ?2->>'$.{c}' ELSE {c} END")
                });
            }
            Some(format!(
                "{c}=CASE WHEN {present} AND json_quote({c}) IS (?3->'$.{c}') THEN ?2->>'$.{c}' ELSE {c} END"
            ))
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("UPDATE {table} SET {assignments} WHERE id=?1")
}

/// 与某一步历史绑定的 App 偏好（JSON 文本，核心不解释内容）。撤销时应从 `from` 还原成 `to`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsStep {
    pub from: String,
    pub to: String,
}

/// 提交时这一步是怎样进历史的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recorded {
    Undoable,
    /// 单步超限：已提交，但这一步不能撤销，之前的历史也清空了。
    Cleared,
    /// 单步超限且要求可撤销：整个编辑已回滚。
    TooLarge,
}

pub(crate) struct Edit<'a>(Transaction<'a>);
impl<'a> std::ops::Deref for Edit<'a> {
    type Target = Transaction<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Edit<'_> {
    pub(crate) fn commit(self) -> Result<(), ProjectError> {
        self.finish(false, None).map(|_| ())
    }

    /// 承诺可撤销的编辑：单步超过历史容量时连同编辑一起回滚并报错。
    pub(crate) fn commit_undoable(self) -> Result<(), ProjectError> {
        match self.finish(true, None)? {
            Recorded::TooLarge => Err(ProjectError::Invalid("这一步改动太多，超出撤销容量".into())),
            _ => Ok(()),
        }
    }

    /// `require_undo` 时单步超过历史容量就连同编辑一起回滚，由调用方征得同意后再放开。
    pub(crate) fn finish(
        self,
        require_undo: bool,
        settings: Option<&SettingsStep>,
    ) -> Result<Recorded, ProjectError> {
        let tx = self.0;
        let mut recorded = Recorded::Undoable;
        if tx.prepare("SELECT 1 FROM pending_changes")?.exists([])? {
            recorded = record(&tx, require_undo, settings)?;
            if recorded == Recorded::TooLarge {
                return Ok(recorded);
            }
            tx.execute("UPDATE edit_state SET revision=revision+1", [])?;
        }
        tx.execute_batch("DELETE FROM pending_changes; DELETE FROM active_edit;")?;
        tx.commit()?;
        Ok(recorded)
    }
}

/// 把本次编辑写进历史，按步数和字节数裁剪最旧的步骤。单步就超过字节上限时不记这一步，
/// 并清空整个历史（否则“撤销”会跳过这一步去撤更早的操作），留一条中文说明给界面。
fn record(
    tx: &Transaction<'_>,
    require_undo: bool,
    settings: Option<&SettingsStep>,
) -> Result<Recorded, ProjectError> {
    let label: String = tx.query_row("SELECT label FROM active_edit", [], |r| r.get(0))?;
    let bytes: i64 = tx.query_row(
        // length 对 TEXT 返回字符数，转成 BLOB 才是 UTF-8 字节数（中文一个字 3 字节）
        "SELECT coalesce(sum(length(CAST(prior AS BLOB))),0)\
         +coalesce(sum(length(CAST(subsequent AS BLOB))),0) FROM pending_changes",
        [],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM edit_log WHERE undone=1", [])?;
    let limit = history_byte_limit();
    if bytes > limit {
        if require_undo {
            return Ok(Recorded::TooLarge);
        }
        tx.execute("DELETE FROM edit_log", [])?;
        let mb = (bytes as f64 / (1024.0 * 1024.0)).max(0.1);
        tx.execute(
            "UPDATE edit_state SET notice=?1",
            [format!(
                "“{label}”改动太多（约 {mb:.1} MB），无法撤销；之前的撤销记录也已清空"
            )],
        )?;
        return Ok(Recorded::Cleared);
    }
    tx.execute(
        "INSERT INTO edit_log(label,bytes,settings_before,settings_after) VALUES(?1,?2,?3,?4)",
        params![
            label,
            bytes,
            settings.map(|s| &s.from),
            settings.map(|s| &s.to)
        ],
    )?;
    let op = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO edit_delta(edit_id,entity,row_id,prior,subsequent)
        SELECT ?1,entity,row_id,prior,subsequent FROM pending_changes ORDER BY rowid",
        [op],
    )?;
    for side in ["prior", "subsequent"] {
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO history_audio
           SELECT ?1,{side}->>'$.render_key' FROM pending_changes
           WHERE entity='segment' AND {side}->>'$.render_key' IS NOT NULL"
            ),
            [op],
        )?;
    }
    tx.execute(
        "DELETE FROM edit_log WHERE id IN (SELECT id FROM (
            SELECT id, sum(bytes) OVER w AS total, row_number() OVER w AS n FROM edit_log
            WINDOW w AS (ORDER BY id DESC ROWS UNBOUNDED PRECEDING))
          WHERE total > ?1 OR n > ?2)",
        params![limit, HISTORY_MAX_STEPS],
    )?;
    tx.execute("UPDATE edit_state SET notice=NULL", [])?;
    Ok(Recorded::Undoable)
}

impl Project {
    pub(crate) fn edit(&self, label: &str) -> Result<Edit<'_>, ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if !tx
            .prepare("SELECT 1 FROM sqlite_temp_master WHERE name='active_edit'")?
            .exists([])?
        {
            tx.execute_batch("CREATE TEMP TABLE active_edit(label TEXT);
              CREATE TEMP TABLE pending_changes(entity TEXT,row_id INTEGER,prior TEXT,subsequent TEXT);")?;
            for &(table, cols) in TABLES {
                let full = |side: &str| {
                    format!(
                        "json_object({})",
                        cols.split(',')
                            .map(|c| format!("'{c}',{side}.{c}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                };
                let old = full("OLD");
                let new = full("NEW");
                let old_diff = update_snapshot(table, cols, "OLD");
                let new_diff = update_snapshot(table, cols, "NEW");
                for (event, key, a, b) in [
                    ("INSERT", "NEW", "NULL", new.as_str()),
                    ("DELETE", "OLD", old.as_str(), "NULL"),
                    ("UPDATE", "NEW", old_diff.as_str(), new_diff.as_str()),
                ] {
                    let changed = if event == "UPDATE" {
                        format!(
                            " AND ({})",
                            cols.split(',')
                                .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
                                .collect::<Vec<_>>()
                                .join(" OR ")
                        )
                    } else {
                        String::new()
                    };
                    tx.execute_batch(&format!(
                        "CREATE TEMP TRIGGER record_{table}_{event} AFTER {event} ON main.{table}
                      WHEN EXISTS(SELECT 1 FROM active_edit){changed}
                      BEGIN INSERT INTO pending_changes VALUES('{table}',{key}.id,{a},{b}); END;"
                    ))?;
                }
            }
        }
        tx.execute("INSERT INTO active_edit VALUES(?1)", [label])?;
        Ok(Edit(tx))
    }
    pub fn text_identity(&self, id: i64) -> Result<TextIdentity, ProjectError> {
        Ok(self.conn.query_row("SELECT text_uid,para_uid,text_version,speaker_source,emotion_source,emotion_locked,performance FROM segment WHERE id=?1",[id],|r|Ok(TextIdentity{
            uid:r.get(0)?, paragraph:r.get(1)?, version:r.get(2)?,speaker_source:r.get(3)?,emotion_source:r.get(4)?,emotion_locked:r.get(5)?,performance:r.get(6)?
        }))?)
    }
    pub fn review_version(&self) -> Result<i64, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT version+revision FROM review_state,edit_state",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn edit_revision(&self) -> Result<i64, ProjectError> {
        Ok(self
            .conn
            .query_row("SELECT revision FROM edit_state WHERE id=1", [], |r| {
                r.get(0)
            })?)
    }
    pub fn edit_status(&self) -> Result<EditStatus, ProjectError> {
        Ok(EditStatus {
            revision: self.edit_revision()?,
            undo: self
                .conn
                .query_row(
                    "SELECT label FROM edit_log WHERE undone=0 ORDER BY id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?,
            redo: self
                .conn
                .query_row(
                    "SELECT label FROM edit_log WHERE undone=1 ORDER BY id LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?,
            notice: self
                .conn
                .query_row("SELECT notice FROM edit_state WHERE id=1", [], |r| r.get(0))?,
        })
    }

    /// 用户看过说明、点了“知道了”：清掉说明。不改历史，也不算一次编辑（revision 不变）。
    pub fn dismiss_edit_notice(&self) -> Result<(), ProjectError> {
        self.conn
            .execute("UPDATE edit_state SET notice=NULL WHERE id=1", [])?;
        Ok(())
    }

    /// 下一步撤销 / 重做要连带还原的偏好；这一步没有绑定偏好时为空。在 `replay_edit` 之前调用。
    pub fn replay_settings(
        &self,
        revision: i64,
        redo: bool,
    ) -> Result<Option<SettingsStep>, ProjectError> {
        if self.edit_revision()? != revision {
            return Err(ProjectError::Invalid("其他窗口已编辑，请刷新后重试".into()));
        }
        let sql = if redo {
            "SELECT settings_before,settings_after FROM edit_log WHERE undone=1 ORDER BY id LIMIT 1"
        } else {
            "SELECT settings_after,settings_before FROM edit_log WHERE undone=0 ORDER BY id DESC LIMIT 1"
        };
        let pair: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(match pair {
            Some((Some(from), Some(to))) => Some(SettingsStep { from, to }),
            _ => None,
        })
    }

    /// 期望版本来自用户看到的历史，另一窗口刚完成新编辑时不撤销别人的操作。
    pub fn replay_edit(&self, revision: i64, redo: bool) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.edit_revision()? != revision {
            return Err(ProjectError::Invalid("其他窗口已编辑，请刷新后重试".into()));
        }
        let op: Option<i64> = tx.query_row(
            if redo {
                "SELECT MIN(id) FROM edit_log WHERE undone=1"
            } else {
                "SELECT MAX(id) FROM edit_log WHERE undone=0"
            },
            [],
            |r| r.get(0),
        )?;
        let op = op.ok_or_else(|| ProjectError::Invalid("没有可恢复的编辑".into()))?;
        let (side, from, order) = if redo {
            ("subsequent", "prior", "ASC")
        } else {
            ("prior", "subsequent", "DESC")
        };
        let next: i64 = tx.query_row(
            "SELECT max(coalesce(max(rev),0),(SELECT value FROM revision_floor))+1 FROM segment",
            [],
            |r| r.get(0),
        )?;
        let mut changed = std::collections::BTreeSet::new();
        let mut touched = std::collections::BTreeSet::new();
        {
            let mut stmt=tx.prepare(&format!("SELECT entity,row_id,{side},{from} IS NULL,
                coalesce(prior->>'$.chapter_id',subsequent->>'$.chapter_id'),
                (prior->>'$.text_uid' IS NOT subsequent->>'$.text_uid' OR prior->>'$.text_raw' IS NOT subsequent->>'$.text_raw'
                 OR prior->>'$.speaker_locked' IS NOT subsequent->>'$.speaker_locked' OR prior->>'$.character_id' IS NOT subsequent->>'$.character_id'),
                prior IS NOT NULL AND subsequent IS NOT NULL AND prior->>'$.rev' IS subsequent->>'$.rev',
                {from}
                FROM edit_delta WHERE edit_id=?1 ORDER BY id {order}"))?;
            let mut rows = stmt.query([op])?;
            while let Some(row) = rows.next()? {
                let table: String = row.get(0)?;
                let id: i64 = row.get(1)?;
                let data: Option<String> = row.get(2)?;
                let insert: bool = row.get(3)?;
                let &(_, cols) = TABLES
                    .iter()
                    .find(|(name, _)| *name == table)
                    .ok_or_else(|| ProjectError::Corrupt("无法识别编辑记录".into()))?;
                let keep_audio = table == "segment" && row.get::<_, bool>(6)?;
                if table == "scene" {
                    changed.insert(row.get::<_, i64>(4)?);
                }
                if table == "segment" {
                    if !keep_audio {
                        touched.insert(id);
                    }
                    if row.get::<_, bool>(5)? {
                        changed.insert(row.get::<_, i64>(4)?);
                    }
                }
                let Some(data) = data else {
                    if matches!(table.as_str(), "chapter" | "book") {
                        return Err(ProjectError::Corrupt("无效的删除记录".into()));
                    }
                    tx.prepare_cached(&format!("DELETE FROM {table} WHERE id=?1"))?
                        .execute([id])?;
                    continue;
                };
                let n = if insert {
                    if matches!(table.as_str(), "chapter" | "book") {
                        return Err(ProjectError::Corrupt("无效的插入记录".into()));
                    }
                    let values = cols
                        .split(',')
                        .map(|c| format!("?2->>'$.{c}'"))
                        .collect::<Vec<_>>()
                        .join(",");
                    tx.prepare_cached(&format!(
                        "INSERT INTO {table}(id,{cols}) VALUES(?1,{values})"
                    ))?
                    .execute(params![id, data])?
                } else {
                    let base: Option<String> = row.get(7)?;
                    tx.prepare_cached(&replay_update_sql(&table, cols, !keep_audio))?
                        .execute(params![id, data, base])?
                };
                if n != 1 {
                    return Err(ProjectError::Invalid("编辑对象已改变，无法恢复".into()));
                }
                if table == "segment" && !keep_audio {
                    // 恢复出的“已就绪”是按当时的声音、档位、换一版算的键；渲染器启动时按当前配置复核
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO ready_check(segment_id)
                         SELECT id FROM segment WHERE id=?1 AND status='Ready' AND render_key IS NOT NULL",
                    )?
                    .execute([id])?;
                }
            }
        }
        {
            let mut bump=tx.prepare("UPDATE segment SET rev=?1,status=CASE WHEN status='Rendering' THEN 'Stale' ELSE status END WHERE id=?2")?;
            for id in touched {
                bump.execute(params![next, id])?;
            }
        }
        for ch in changed {
            note_chapter_change(&tx, ch, ChapterChange::Text)?;
        }
        tx.execute(
            "UPDATE edit_log SET undone=?1 WHERE id=?2",
            params![!redo, op],
        )?;
        tx.execute("UPDATE edit_state SET revision=revision+1, notice=NULL", [])?;
        crate::write::touch(&tx, self.book_id)?;
        tx.commit()?;
        Ok(())
    }
}
