// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 进度事件的计数，按章保存在内存里。
//!
//! 口径与 `Project::progress_counts` 一致：排队中的章里未就绪且未失败的句数（queued），
//! 排队中和已完成的章里就绪、失败的句数。启动和排队时做一次聚合 SQL（`reload`），
//! 之后只在某章的句子状态变化时用这一章的聚合结果替换它的计数，不再扫全表。
//! 界面那条连接改了别的章（例如改字把就绪句变成过时），这一章的计数要等它下次有句子
//! 完成时才刷新；进度只是展示用，可以接受。

use std::collections::HashMap;

use aw_project::{ChapterProgress, JobState, RenderStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChapterCounts {
    queued_job: bool,
    total: u32,
    ready: u32,
    failed: u32,
}

#[derive(Debug, Default)]
pub(crate) struct ProgressTracker {
    chapters: HashMap<i64, ChapterCounts>,
}

impl ProgressTracker {
    /// 用一次聚合查询的结果整体替换。
    pub fn reload(&mut self, rows: &[ChapterProgress]) {
        self.chapters = rows
            .iter()
            .filter(|r| matches!(r.state, JobState::Queued | JobState::Done))
            .map(|r| {
                let counts = ChapterCounts {
                    queued_job: r.state == JobState::Queued,
                    total: r.total,
                    ready: r.ready,
                    failed: r.failed,
                };
                (r.chapter_id, counts)
            })
            .collect();
    }

    /// 某章句子状态变了。不在队列里的章（只因播放提示 / 当前章而合成）不计。
    pub fn update(&mut self, chapter_id: i64, status: &RenderStatus) {
        if let Some(c) = self.chapters.get_mut(&chapter_id) {
            c.total = status.total;
            c.ready = status.ready;
            c.failed = status.failed;
        }
    }

    /// 排队中的任务完成。
    pub fn job_done(&mut self, chapter_id: i64) {
        if let Some(c) = self.chapters.get_mut(&chapter_id) {
            c.queued_job = false;
        }
    }

    /// 排队中的任务被取消（已完成的任务取消不动，与 `set_job_state` 一致）。
    pub fn job_cancelled(&mut self, chapter_id: i64) {
        if self.chapters.get(&chapter_id).is_some_and(|c| c.queued_job) {
            self.chapters.remove(&chapter_id);
        }
    }

    pub fn all_cancelled(&mut self) {
        self.chapters.retain(|_, c| !c.queued_job);
    }

    /// (queued, ready, failed)
    pub fn totals(&self) -> (u32, u32, u32) {
        self.chapters.values().fold((0, 0, 0), |(q, r, f), c| {
            let pending = if c.queued_job {
                c.total.saturating_sub(c.ready + c.failed)
            } else {
                0
            };
            (q + pending, r + c.ready, f + c.failed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        chapter_id: i64,
        state: JobState,
        total: u32,
        ready: u32,
        failed: u32,
    ) -> ChapterProgress {
        ChapterProgress {
            chapter_id,
            state,
            total,
            ready,
            failed,
        }
    }

    fn status(total: u32, ready: u32, failed: u32) -> RenderStatus {
        RenderStatus {
            total,
            ready,
            failed,
            ..RenderStatus::default()
        }
    }

    #[test]
    fn counts_follow_updates_and_job_changes() {
        let mut t = ProgressTracker::default();
        t.reload(&[
            row(1, JobState::Queued, 10, 2, 1),
            row(2, JobState::Done, 5, 5, 0),
            row(3, JobState::Cancelled, 7, 0, 0),
        ]);
        assert_eq!(t.totals(), (7, 7, 1));
        t.update(1, &status(10, 3, 1));
        t.update(9, &status(4, 4, 0));
        assert_eq!(t.totals(), (6, 8, 1));
        t.job_done(1);
        assert_eq!(t.totals(), (0, 8, 1));
        t.job_cancelled(2);
        assert_eq!(t.totals(), (0, 8, 1));
        t.reload(&[
            row(1, JobState::Queued, 10, 3, 1),
            row(2, JobState::Done, 5, 5, 0),
        ]);
        t.all_cancelled();
        assert_eq!(t.totals(), (0, 5, 0));
    }
}
