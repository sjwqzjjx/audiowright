// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 队列面板的分页查询。全书排队时有上千章：只统计要显示的那些章的句子，总数只数任务表。

use rusqlite::params;

use crate::{JobState, Project, ProjectError, QueuedChapter};

/// 队列面板一个标签页的前若干章，以及两个标签页各自的总章数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePage {
    pub chapters: Vec<QueuedChapter>,
    pub queued: u32,
    pub done: u32,
}

impl Project {
    /// 处于 `state` 的前 `limit` 章：`first` 里的章（正在合成的）最前，
    /// 其余排队中的按调度顺序，已完成的按排队时间倒序。
    /// 队列随渲染不断变化，要更多时加大 `limit` 重读，不按偏移量续读（会漏行或重复）。
    pub fn queue_page(
        &self,
        state: JobState,
        first: &[i64],
        limit: u32,
    ) -> Result<QueuePage, ProjectError> {
        // 总数和列表在同一个读事务里取，不会互相矛盾
        let tx = self.conn.unchecked_transaction()?;
        let (queued, done) = tx.query_row(
            "SELECT COALESCE(SUM(j.state = 'Queued'), 0), COALESCE(SUM(j.state = 'Done'), 0) \
             FROM render_job j JOIN chapter c ON c.id = j.chapter_id WHERE c.book_id = ?1",
            [self.book_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let first = format!(
            "[{}]",
            first
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );
        let mut jobs = tx.prepare_cached(
            "SELECT j.chapter_id, c.title, v.title \
             FROM render_job j JOIN chapter c ON c.id = j.chapter_id \
             LEFT JOIN volume v ON v.id = c.volume_id \
             WHERE c.book_id = ?1 AND j.state = ?2 \
             ORDER BY j.chapter_id IN (SELECT value FROM json_each(?3)) DESC, \
             CASE WHEN j.state = 'Queued' THEN -j.priority ELSE 0 END, \
             CASE WHEN j.state = 'Queued' THEN j.enqueued_at ELSE -j.enqueued_at END, c.idx \
             LIMIT ?4",
        )?;
        let mut counts = tx.prepare_cached(
            "SELECT COALESCE(SUM(status = 'Ready'), 0), COUNT(*) FROM segment WHERE chapter_id = ?1",
        )?;
        let chapters = jobs
            .query_map(params![self.book_id, state.as_str(), first, limit], |r| {
                let chapter_id = r.get(0)?;
                let (ready, total) =
                    counts.query_row([chapter_id], |c| Ok((c.get(0)?, c.get(1)?)))?;
                Ok(QueuedChapter {
                    chapter_id,
                    title: r.get(1)?,
                    volume_title: r.get(2)?,
                    ready,
                    total,
                    state,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop((jobs, counts));
        tx.commit()?;
        Ok(QueuePage {
            chapters,
            queued,
            done,
        })
    }
}
