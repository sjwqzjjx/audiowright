// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 编辑只让所在章的选角失效（章版本号 + 待补跑标记），其余章的草稿和进度照常可用。
//! 从 casting_store 拆出，纯搬移。

use rusqlite::{OptionalExtension, Transaction, params};

use crate::ProjectError;
use crate::casting_store::{CORRUPT_EXPIRED, PLAN_VERSION, expire_plan};

/// 一章发生了什么变化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChapterChange {
    /// 改了这一章某句的原文（删句重建，句子 ID 可能被复用）。
    Text,
    /// 打开朗读。
    NarrateOn,
    /// 关掉朗读。
    NarrateOff,
}

/// 范围是否包含这一章。`None` 表示范围记录损坏。
pub(crate) fn scope_contains(
    tx: &Transaction<'_>,
    scope: &str,
    chapter: i64,
    change: ChapterChange,
) -> Result<Option<bool>, ProjectError> {
    let scope = serde_json::from_str::<serde_json::Value>(scope).unwrap_or_default();
    // 新计划把原范围和分批参数一起保存，旧任务仍可直接存 "Book" 或 {"Chapters":[…]}。
    let scope = scope.get("scope").unwrap_or(&scope);
    if scope == "Book" {
        return Ok(Some(match change {
            ChapterChange::NarrateOn | ChapterChange::NarrateOff => true,
            // 整书只选朗读章
            ChapterChange::Text => tx.query_row(
                "SELECT narrate FROM chapter WHERE id = ?1",
                [chapter],
                |r| r.get::<_, bool>(0),
            )?,
        }));
    }
    let Some(ids) = scope.get("Chapters").and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    if ids.iter().any(|id| id.as_i64().is_none()) {
        return Ok(None);
    }
    // 指定章节的任务不看朗读开关
    Ok(Some(
        change == ChapterChange::Text && ids.iter().any(|id| id.as_i64() == Some(chapter)),
    ))
}

/// 与编辑共用事务。改动只让这一章失效，其余章的草稿、游标照常可用：
/// - 章的选角版本号 + 1：该章在飞的旧批结果写回时被拒绝（句子 ID 可能已被新句复用）；
/// - 说话标签、上下文可能影响同章其他台词，改正文后撤下整章自动草稿，不碰已应用的人工锁定；
/// - 已跑过的章（游标所在章及之前、或已待审核）记为待补跑，续跑时按新正文整章重选；
///   还没跑到的章不用记，跑到时自然读新正文；
/// - 关掉朗读的章删掉草稿与补跑标记，打开朗读的章记为待补跑。
pub(crate) fn note_chapter_change(
    tx: &Transaction<'_>,
    chapter: i64,
    change: ChapterChange,
) -> Result<(), ProjectError> {
    tx.execute(
        "UPDATE chapter SET casting_epoch = casting_epoch + 1 WHERE id = ?1",
        [chapter],
    )?;
    let job: Option<(String, String, Option<i64>)> = tx
        .query_row(
            "SELECT state, scope, cursor_chapter FROM casting_job \
             WHERE plan_version = ?1 AND state <> 'Idle'",
            [PLAN_VERSION],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((state, scope, cursor)) = job else {
        return Ok(());
    };
    match scope_contains(tx, &scope, chapter, change)? {
        None => return expire_plan(tx, CORRUPT_EXPIRED),
        Some(false) => return Ok(()),
        Some(true) => {}
    }
    let judged: bool = tx.query_row(
        // 几章同时判时游标可能停在靠前的章，存过批的章也算判过
        "SELECT EXISTS (SELECT 1 FROM casting_chapter_done WHERE chapter_id = ?1)
            OR EXISTS (SELECT 1 FROM casting_batch_plan WHERE chapter_id = ?1)",
        [chapter],
        |r| r.get(0),
    )?;
    if change != ChapterChange::NarrateOn {
        crate::casting_progress::clear_chapter(tx, chapter)?;
        // 整份草稿已空时，旧角色和合并建议也没有剩余依据。
        tx.execute(
            "DELETE FROM casting_draft_character WHERE NOT EXISTS (SELECT 1 FROM casting_draft)",
            [],
        )?;
    }
    let redo = match change {
        ChapterChange::NarrateOff => {
            tx.execute(
                "DELETE FROM casting_redo_chapter WHERE chapter_id = ?1",
                [chapter],
            )?;
            false
        }
        ChapterChange::NarrateOn => true,
        ChapterChange::Text => judged || state == "PendingReview" || reached(tx, chapter, cursor)?,
    };
    if redo {
        tx.execute(
            "INSERT OR IGNORE INTO casting_redo_chapter (chapter_id) VALUES (?1)",
            [chapter],
        )?;
    }
    Ok(())
}

/// 主游标是否已经走到（或走过）这一章。
fn reached(tx: &Transaction<'_>, chapter: i64, cursor: Option<i64>) -> Result<bool, ProjectError> {
    let Some(cursor) = cursor else {
        return Ok(false);
    };
    let reached = tx
        .query_row(
            "SELECT a.idx <= b.idx FROM chapter a, chapter b WHERE a.id = ?1 AND b.id = ?2",
            params![chapter, cursor],
            |r| r.get::<_, bool>(0),
        )
        .optional()?;
    // 游标所在章找不到时保守地补跑
    Ok(reached.unwrap_or(true))
}
