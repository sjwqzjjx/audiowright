// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 试听计划（设计 §11-2）、云端声音替换、角色示例台词。

use rusqlite::{OptionalExtension, params};

use crate::characters::STALE_SET;
use crate::{NarrationMode, Project, ProjectError};

/// 一章的试听句（按出现顺序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewChapter {
    pub chapter_id: i64,
    pub segment_ids: Vec<i64>,
}

/// 多人模式每章取的角色数；单人模式每章取的句数。
const PREVIEW_SPEAKERS: usize = 2;
const SINGLE_PREVIEW_LINES: usize = 2;

const SPOKEN: &str = "trim(s.text_spoken) != ''";

impl Project {
    /// 朗读章按章序：多人模式取开头 1 句旁白 + 本章台词最多的 2 个角色各自第一句；
    /// 单人模式取开头 2 句（旁白或台词）。
    pub fn preview_plan(&self) -> Result<Vec<PreviewChapter>, ProjectError> {
        let multi = self.narration_mode()? == NarrationMode::Multi;
        let chapters: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM chapter WHERE book_id = ?1 AND narrate = 1 ORDER BY idx")?
            .query_map([self.book_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        chapters
            .into_iter()
            .map(|chapter_id| {
                let segment_ids = if multi {
                    self.multi_preview(chapter_id)?
                } else {
                    self.first_lines(
                        chapter_id,
                        "('Narration', 'Dialogue')",
                        SINGLE_PREVIEW_LINES,
                    )?
                };
                Ok(PreviewChapter {
                    chapter_id,
                    segment_ids,
                })
            })
            .collect()
    }

    fn first_lines(&self, chapter: i64, kinds: &str, n: usize) -> Result<Vec<i64>, ProjectError> {
        let sql = format!(
            "SELECT s.id FROM segment s WHERE s.chapter_id = ?1 AND s.kind IN {kinds} AND {SPOKEN} \
             ORDER BY s.idx LIMIT ?2"
        );
        let limit = i64::try_from(n).unwrap_or(i64::MAX);
        Ok(self
            .conn
            .prepare(&sql)?
            .query_map(params![chapter, limit], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    fn multi_preview(&self, chapter: i64) -> Result<Vec<i64>, ProjectError> {
        let mut ids = self.first_lines(chapter, "('Narration')", 1)?;
        let speakers: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT s.character_id FROM segment s JOIN character k ON k.id = s.character_id \
                 WHERE s.chapter_id = ?1 AND s.kind = 'Dialogue' AND k.is_narrator = 0 AND {SPOKEN} \
                 GROUP BY s.character_id ORDER BY COUNT(*) DESC, MIN(s.idx) LIMIT ?2"
            ))?
            .query_map(
                params![chapter, i64::try_from(PREVIEW_SPEAKERS).unwrap_or(2)],
                |r| r.get(0),
            )?
            .collect::<Result<_, _>>()?;
        for who in speakers {
            let first: Option<i64> = self
                .conn
                .query_row(
                    &format!(
                        "SELECT s.id FROM segment s WHERE s.chapter_id = ?1 AND s.character_id = ?2 \
                         AND s.kind = 'Dialogue' AND {SPOKEN} ORDER BY s.idx LIMIT 1"
                    ),
                    params![chapter, who],
                    |r| r.get(0),
                )
                .optional()?;
            ids.extend(first);
        }
        let mut order: Vec<(u32, i64)> = ids
            .into_iter()
            .map(|id| Ok((self.segment(id)?.idx, id)))
            .collect::<Result<_, ProjectError>>()?;
        order.sort_unstable();
        Ok(order.into_iter().map(|(_, id)| id).collect())
    }

    /// 本书用到的云端声音（书默认、角色、单句换声音里 `volc:` 开头的），去重。
    pub fn cloud_voices_in_use(&self) -> Result<Vec<String>, ProjectError> {
        Ok(self
            .conn
            .prepare(
                "SELECT default_voice_id AS v FROM book WHERE id = ?1 \
                 UNION SELECT voice_id FROM character WHERE book_id = ?1 \
                 UNION SELECT s.voice_override FROM segment s JOIN chapter c ON c.id = s.chapter_id \
                   WHERE c.book_id = ?1",
            )?
            .query_map([self.book_id], |r| r.get::<_, Option<String>>(0))?
            .filter_map(|v| match v {
                Ok(Some(v)) if v.starts_with("volc:") => Some(Ok(v)),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<Result<_, _>>()?)
    }

    /// 把书默认、角色、单句换声音里的 `from` 全部换成 `to`（一个事务），受影响的已就绪句置过时。
    /// 返回置过时的句数。书默认变了时渲染器要重启。
    pub fn replace_voice(&self, from: &str, to: &str) -> Result<u32, ProjectError> {
        let to = to.trim();
        if to.is_empty() || from == to {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let book_changed = tx.execute(
            "UPDATE book SET default_voice_id = ?1 WHERE id = ?2 AND default_voice_id = ?3",
            params![to, self.book_id, from],
        )? > 0;
        let mut n = 0;
        if book_changed {
            n += tx.execute(
                &format!(
                    "UPDATE segment SET {STALE_SET} WHERE status = 'Ready' AND kind != 'Pause' \
                     AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?1)"
                ),
                [self.book_id],
            )?;
        }
        n += tx.execute(
            &format!(
                "UPDATE segment SET {STALE_SET} WHERE status = 'Ready' AND kind != 'Pause' \
                 AND character_id IN (SELECT id FROM character WHERE book_id = ?1 AND voice_id = ?2)"
            ),
            params![self.book_id, from],
        )?;
        tx.execute(
            "UPDATE character SET voice_id = ?1 WHERE book_id = ?2 AND voice_id = ?3",
            params![to, self.book_id, from],
        )?;
        n += tx.execute(
            "UPDATE segment SET voice_override = ?1, \
             status = CASE WHEN status = 'Ready' THEN 'Stale' ELSE status END, rev = rev + 1 \
             WHERE voice_override = ?2 \
             AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?3)",
            params![to, from, self.book_id],
        )?;
        tx.commit()?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 角色的一句真实台词（按章序、句序第一句），给“试听该角色”用；没有台词为 None。
    pub fn character_sample_segment(&self, character_id: i64) -> Result<Option<i64>, ProjectError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT s.id FROM segment s JOIN chapter c ON c.id = s.chapter_id \
                     WHERE s.character_id = ?1 AND c.book_id = ?2 AND s.kind = 'Dialogue' AND {SPOKEN} \
                     ORDER BY c.idx, s.idx LIMIT 1"
                ),
                params![character_id, self.book_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}
