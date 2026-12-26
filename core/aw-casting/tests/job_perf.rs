// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 离线固定长书，记录首请求、续跑及角色行写入量。可配合 /usr/bin/time -l 采样峰值。
mod common;

use aw_casting::{CastingConfig, CastingEvent, CastingRunner, CastingScope};
use common::{FakeLlm, auto_responder, events, make_book, wait_terminal};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[test]
#[ignore = "长书性能采样，需要 sqlite3 命令"]
fn book_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 80, 40);
    let sql = |s: &str| {
        let out = std::process::Command::new("sqlite3")
            .arg(path.join("project.sqlite"))
            .arg(s)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        String::from_utf8(out.stdout).unwrap()
    };
    sql("CREATE TABLE edits(n INTEGER); INSERT INTO edits VALUES(0);
        CREATE TRIGGER track AFTER INSERT ON casting_draft_character BEGIN UPDATE edits SET n=n+1; END;");
    let config = CastingConfig {
        batch_dialogue: 10,
        context_lines: 2,
    };
    for resume in [false, true] {
        let start = Instant::now();
        let first = Arc::new(Mutex::new(None));
        let timing = first.clone();
        let auto = auto_responder(&["林舟", "苏晴"]);
        let llm = Arc::new(
            FakeLlm::scripted(vec![]).with_fallback(Box::new(move |req| {
                timing.lock().unwrap().get_or_insert(start.elapsed());
                if !resume && req.user.contains("第40章第0句话") {
                    return Err(aw_cloud::LlmError::Network("中断".into()));
                }
                auto(req)
            })),
        );
        let (listener, rx) = events();
        let _runner = if resume {
            CastingRunner::resume(&path, llm.clone(), "fake", listener, config)
        } else {
            CastingRunner::start(
                &path,
                CastingScope::Book,
                llm.clone(),
                "fake",
                listener,
                config,
            )
        }
        .unwrap();
        let events = wait_terminal(&rx);
        let elapsed = start.elapsed();
        let p = aw_project::Project::open(&path).unwrap();
        let job = p.casting_job().unwrap().unwrap();
        eprintln!(
            "续跑={resume} 首请求={:?} 总耗时={elapsed:?} 请求={} 角色累计写入={} 游标={:?}/{}",
            first.lock().unwrap(),
            llm.requests().len(),
            sql("SELECT n FROM edits").trim(),
            job.cursor_chapter,
            job.cursor_batch
        );
        assert_eq!(job.cursor_batch, 4);
        assert_eq!(
            p.casting_drafts().unwrap().len(),
            if resume { 3200 } else { 1600 }
        );
        assert!(matches!(events.last(), Some(CastingEvent::ReadyForReview { .. })) == resume);
    }
}

/// 多角色长书：每章若干局部称谓和本名，逐批并入角色表。证据按章索引，单批耗时不应随全书证据量增长。
#[test]
#[ignore = "长书身份证据规模采样：cargo test --release -p aw-casting --test job_perf -- --ignored --nocapture"]
fn many_local_titles_scale_with_chapter_not_book() {
    use aw_casting::{Line, LineKind, Roster, RosterEntry, make_batches};
    use aw_project::{AgeGroup, Gender};
    let titles = [
        "师父", "大王", "掌柜", "夫人", "老爷", "师兄", "先生", "大人",
    ];
    let entry = |name: &str| RosterEntry {
        person_id: None,
        name: name.into(),
        aliases: vec![],
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        existing_id: None,
        first_seen_segment: None,
    };
    let mut roster = Roster::default();
    let mut timings = Vec::new();
    for chapter in 0..200i64 {
        let start = Instant::now();
        for no in 0..20u32 {
            let mut lines = Vec::new();
            for (i, t) in titles.iter().enumerate() {
                let id = chapter * 10_000 + i64::from(no) * 100 + i as i64;
                lines.push(Line {
                    kind: LineKind::Narration,
                    para: i as u32,
                    text: format!("{t}说："),
                    segment_ids: vec![id],
                    note: None,
                });
                lines.push(Line {
                    kind: LineKind::Dialogue,
                    para: i as u32,
                    text: format!("“第{no}批。角色{chapter}-{i}来了。”"),
                    segment_ids: vec![id + 50],
                    note: None,
                });
            }
            let mut batch = make_batches(chapter, &lines, 40, 0).remove(0);
            batch.no = no;
            // 同章相邻批带前文，局部称谓在章内沿用同一个区分键。
            if no > 0 {
                batch.context = lines[..2].to_vec();
            }
            let mut found: Vec<_> = titles.iter().map(|t| entry(t)).collect();
            found.push(entry(&format!("角色{chapter}-0")));
            roster.merge_in_batch(&batch, &mut found, aw_text::Lang::Zh);
        }
        timings.push(start.elapsed());
    }
    let head: std::time::Duration = timings[..20].iter().sum();
    let tail: std::time::Duration = timings[timings.len() - 20..].iter().sum();
    eprintln!(
        "角色={} 证据={} 前20章={head:?} 后20章={tail:?}",
        roster.entries().len(),
        roster.identity_evidence().len()
    );
    assert!(roster.identity_evidence().len() > 30_000);
    assert!(roster.entries().len() < 2_000, "章内称谓应沿用同一区分键");
    // 证据只按本章索引（采样确认热点里已没有证据扫描）。剩余增长来自角色表本身的线性查找
    // （resolve / merge_one 按角色数），这里只设宽松上限防止退回按全书证据扫描。
    assert!(
        tail < std::time::Duration::from_secs(10),
        "{head:?} {tail:?}"
    );
}
