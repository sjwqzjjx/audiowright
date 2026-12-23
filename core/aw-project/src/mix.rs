// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 混音编辑只改变时间线，参与项目撤销和导出快照，不改动人声状态。
use crate::{Project, ProjectError};
use rusqlite::{OptionalExtension, Transaction, params};

/// 锚点句及其章内序号。序号用来在锚点句不进拼接时按原文顺序找邻近句。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixAnchor {
    pub id: i64,
    pub idx: u32,
}

pub struct MixRow {
    pub id: i64,
    /// `None` 表示原句已不在本章。
    pub first: Option<MixAnchor>,
    pub last: Option<MixAnchor>,
    pub scene_end: Option<MixAnchor>,
    pub config: String,
}

/// 删除锚点句之前调用：起点移到后一句，终点移到前一句，随同一步编辑可撤销。
/// 双锚点只在自己的区间内移动，跟随场景的只在本场内移动，其余限本章。
/// 场景首句被删时，边界也移到后一句，场景从剩下的第一句开始，前一场的音轨不会盖过来；
/// 后一句已是另一场的开头时，这一场没有句子了，边界留作悬空。
/// 没有可移的句子（例如整个区间只有这一句）时保留悬空标记，由界面和导出列出。
pub(crate) fn reanchor_removed(
    tx: &Transaction<'_>,
    chapter: i64,
    idx: u32,
    uid: &str,
) -> Result<(), ProjectError> {
    let uid_at = |i: u32| {
        tx.query_row(
            "SELECT text_uid FROM segment WHERE chapter_id=?1 AND idx=?2",
            params![chapter, i],
            |r| r.get::<_, String>(0),
        )
        .optional()
    };
    if let Some(next) = uid_at(idx + 1)? {
        // 双锚点以外的模式不看终点，起止一起移动。
        tx.execute(
            "UPDATE mix_event SET start_uid=?1,end_uid=CASE WHEN end_uid=?2 THEN ?1 ELSE end_uid END
             WHERE start_uid=?2 AND CASE coalesce(json_extract(config,'$.range_mode'),'')
               WHEN 'range' THEN end_uid<>?2
               WHEN 'scene' THEN NOT EXISTS(SELECT 1 FROM scene WHERE start_uid=?1)
               ELSE 1 END",
            params![next, uid],
        )?;
        tx.execute(
            "UPDATE scene SET start_uid=?1 WHERE start_uid=?2
             AND NOT EXISTS(SELECT 1 FROM scene WHERE start_uid=?1)",
            params![next, uid],
        )?;
    }
    if let Some(prev) = idx.checked_sub(1).map(uid_at).transpose()?.flatten() {
        tx.execute(
            "UPDATE mix_event SET end_uid=?1 WHERE end_uid=?2 AND start_uid<>?2",
            params![prev, uid],
        )?;
    }
    Ok(())
}

fn stale() -> ProjectError {
    ProjectError::Invalid("混音或正文已更改，请刷新后再操作".into())
}

impl Project {
    pub fn mix_rows(&self, ch: i64) -> Result<Vec<MixRow>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id,a.id,b.id,m.config,a.idx,b.idx
          FROM mix_event m
          LEFT JOIN segment a ON a.text_uid=m.start_uid AND a.chapter_id=m.chapter_id
          LEFT JOIN segment b ON b.text_uid=m.end_uid AND b.chapter_id=m.chapter_id
          WHERE m.chapter_id=?1 ORDER BY m.id",
        )?;
        let anchor =
            |id: Option<i64>, idx: Option<u32>| id.zip(idx).map(|(id, idx)| MixAnchor { id, idx });
        let mut rows = stmt.query([ch])?;
        let mut entries = Vec::new();
        while let Some(r) = rows.next()? {
            entries.push((
                r.get::<_, Option<u32>>(4)?,
                MixRow {
                    id: r.get(0)?,
                    first: anchor(r.get(1)?, r.get(4)?),
                    last: anchor(r.get(2)?, r.get(5)?),
                    scene_end: None,
                    config: r.get(3)?,
                },
            ));
        }
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        // 场景范围随下一个边界自动收缩或延伸，末场跟随章末。
        let mut ends = self
            .conn
            .prepare(
                "SELECT s.idx,e.id,e.idx FROM scene c
          JOIN segment s ON s.text_uid=c.start_uid AND s.chapter_id=c.chapter_id
          JOIN segment e ON e.idx=s.idx-1 AND e.chapter_id=c.chapter_id
          WHERE c.chapter_id=?1 ORDER BY s.idx",
            )?
            .query_map([ch], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    MixAnchor {
                        id: r.get(1)?,
                        idx: r.get(2)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let last = self
            .conn
            .query_row(
                "SELECT id,idx FROM segment WHERE chapter_id=?1 ORDER BY idx DESC LIMIT 1",
                [ch],
                |r| {
                    Ok(MixAnchor {
                        id: r.get(0)?,
                        idx: r.get(1)?,
                    })
                },
            )
            .optional()?;
        if let Some(last) = last {
            ends.push((u32::MAX, last));
        }
        Ok(entries
            .into_iter()
            .map(|(idx, mut row)| {
                if let Some(i) = idx {
                    row.scene_end = ends
                        .get(ends.partition_point(|&(n, _)| n <= i))
                        .map(|x| x.1);
                }
                row
            })
            .collect())
    }

    pub fn save_mix_row(
        &self,
        revision: i64,
        id: Option<i64>,
        first: i64,
        last: i64,
        config: &str,
    ) -> Result<i64, ProjectError> {
        let tx = self.edit("编辑音轨")?;
        if self.edit_status()?.revision != revision {
            return Err(stale());
        }
        let (ch, _, _) = self.selection(first, last)?;
        let a = self.text_identity(first)?.uid;
        let b = self.text_identity(last)?.uid;
        let key = if let Some(id) = id {
            if tx.execute("UPDATE mix_event SET start_uid=?1,end_uid=?2,config=?3 WHERE id=?4 AND chapter_id=?5",params![a,b,config,id,ch])?!=1 {return Err(stale());}
            id
        } else {
            tx.execute(
                "INSERT INTO mix_event(chapter_id,start_uid,end_uid,config) VALUES(?1,?2,?3,?4)",
                params![ch, a, b, config],
            )?;
            tx.last_insert_rowid()
        };
        tx.commit_undoable()?;
        Ok(key)
    }

    pub fn delete_mix_row(&self, revision: i64, id: i64) -> Result<(), ProjectError> {
        let tx = self.edit("移除音轨")?;
        if self.edit_status()?.revision != revision
            || tx.execute("DELETE FROM mix_event WHERE id=?1", [id])? != 1
        {
            return Err(stale());
        }
        tx.commit_undoable()
    }
}
