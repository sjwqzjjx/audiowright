// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 队列面板的分页查询：按状态分开、只读前若干章、两边总数始终完整。

mod common;

use aw_project::{JobState, Project, QueuePage};

fn queued_book() -> (tempfile::TempDir, Project, [i64; 3]) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let ids = p.book_chapter_ids().unwrap();
    let ids: [i64; 3] = ids.try_into().unwrap();
    p.enqueue_chapters(&ids, 0).unwrap();
    (dir, p, ids)
}

fn chapter_ids(page: &QueuePage) -> Vec<i64> {
    page.chapters.iter().map(|c| c.chapter_id).collect()
}

#[test]
fn page_is_limited_but_totals_are_complete() {
    let (_dir, p, [c1, c2, c3]) = queued_book();
    let page = p.queue_page(JobState::Queued, &[], 2).unwrap();
    assert_eq!(chapter_ids(&page), vec![c1, c2]);
    assert_eq!((page.queued, page.done), (3, 0));
    let more = p.queue_page(JobState::Queued, &[], 4).unwrap();
    assert_eq!(chapter_ids(&more), vec![c1, c2, c3]);
    let total = p.chapter_render_status(c1).unwrap().total;
    assert_eq!((more.chapters[0].ready, more.chapters[0].total), (0, total));
}

#[test]
fn finished_and_waiting_chapters_are_separate_and_cancelled_ones_hidden() {
    let (_dir, p, [c1, c2, c3]) = queued_book();
    p.set_job_state(c1, JobState::Done).unwrap();
    p.set_job_state(c2, JobState::Cancelled).unwrap();
    let waiting = p.queue_page(JobState::Queued, &[], 10).unwrap();
    assert_eq!(chapter_ids(&waiting), vec![c3]);
    let done = p.queue_page(JobState::Done, &[], 10).unwrap();
    assert_eq!(chapter_ids(&done), vec![c1]);
    assert_eq!(done.chapters[0].state, JobState::Done);
    assert_eq!((waiting.queued, waiting.done), (1, 1));
    assert_eq!((done.queued, done.done), (1, 1));
}

#[test]
fn chapters_being_rendered_come_first_even_beyond_the_page() {
    let (_dir, p, [c1, c2, c3]) = queued_book();
    let page = p.queue_page(JobState::Queued, &[c3], 2).unwrap();
    assert_eq!(chapter_ids(&page), vec![c3, c1]);
    // 置顶的章不在这个状态里时不影响结果
    p.set_job_state(c3, JobState::Done).unwrap();
    let page = p.queue_page(JobState::Queued, &[c3], 2).unwrap();
    assert_eq!(chapter_ids(&page), vec![c1, c2]);
}
