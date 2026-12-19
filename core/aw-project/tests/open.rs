// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 打开项目与读接口。

mod common;

use std::os::unix::fs::PermissionsExt;

use aw_project::{ChapterKind, Project, ProjectError, SegmentKind, Structure};
use aw_text::Lang;
use common::{SAMPLE, create};
use rusqlite::Connection;

fn sql(dest: &std::path::Path, stmt: &str) {
    Connection::open(dest.join("project.sqlite"))
        .expect("db")
        .execute_batch(stmt)
        .expect("sql");
}

#[test]
fn open_reads_book_volumes_chapters() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, created) = create(dir.path(), SAMPLE);
    let p = Project::open(&dest).expect("打开");
    assert_eq!(p.summary().expect("summary"), created);
    let book = p.book().expect("book");
    assert_eq!(
        (book.title.as_str(), book.language, book.structure),
        ("书", Lang::Zh, Structure::Volumes)
    );
    let vols = p.volumes().expect("卷");
    assert_eq!(
        vols.iter()
            .map(|v| (v.idx, v.title.as_str(), v.chapter_count))
            .collect::<Vec<_>>(),
        vec![(0, "第一卷 少年", 2), (1, "第二卷 青年", 1)]
    );
    let chapters = p.chapters().expect("章");
    assert_eq!(chapters.len(), 4);
    assert_eq!(chapters[0].kind, ChapterKind::Front);
    assert!(!chapters[0].narrate);
    assert_eq!(chapters[1].volume_id, Some(vols[0].id));
    assert_eq!(chapters[1].display_title, "第一章 开始");
    assert_eq!(chapters[1].segment_count, 7);
}

#[test]
fn flat_display_title() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    let p = Project::open(&dest).expect("打开");
    p.set_structure(Structure::Flat).expect("改结构");
    let chapters = p.chapters().expect("章");
    assert_eq!(chapters[1].display_title, "第一卷 少年 · 第一章 开始");
    assert_eq!(chapters[1].title, "第一章 开始");
    assert_eq!(chapters[0].display_title, "内容简介");
    assert_eq!(p.book().expect("book").structure, Structure::Flat);
}

#[test]
fn paging_segments() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    let p = Project::open(&dest).expect("打开");
    let ch = p.chapters().expect("章")[1].id;
    let first = p.segments(ch, 0, 3).expect("第一页");
    let rest = p.segments(ch, 3, 100).expect("第二页");
    assert_eq!(first.len(), 3);
    assert_eq!(rest.len(), 4);
    assert_eq!(first[0].kind, SegmentKind::Heading);
    assert_eq!(rest[0].idx, 3);
    assert_eq!(rest[2].pause_ms, Some(400));
    let one = p.segment(rest[0].id).expect("单句");
    assert_eq!(one, rest[0]);
    assert!(matches!(p.segment(999_999), Err(ProjectError::Invalid(_))));
}

#[test]
fn open_missing_is_not_found() {
    let dir = tempfile::tempdir().expect("临时目录");
    assert!(matches!(
        Project::open(&dir.path().join("none.awproj")),
        Err(ProjectError::NotFound)
    ));
    let empty = dir.path().join("empty.awproj");
    std::fs::create_dir(&empty).expect("建目录");
    assert!(matches!(
        Project::open(&empty),
        Err(ProjectError::Corrupt(_))
    ));
}

#[test]
fn open_not_sqlite_is_corrupt() {
    let dir = tempfile::tempdir().expect("临时目录");
    let bad = dir.path().join("bad.awproj");
    std::fs::create_dir(&bad).expect("建目录");
    std::fs::write(bad.join("project.sqlite"), vec![7u8; 4096]).expect("写垃圾");
    assert!(matches!(Project::open(&bad), Err(ProjectError::Corrupt(_))));
}

#[test]
fn open_readonly_permission() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let result = Project::open(&dest);
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    assert!(
        matches!(result, Err(ProjectError::PermissionDenied)),
        "{:?}",
        result.err()
    );
}

#[test]
fn schema_too_new() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    sql(&dest, "UPDATE schema_version SET version = 99;");
    assert!(matches!(
        Project::open(&dest),
        Err(ProjectError::SchemaTooNew)
    ));
}

#[test]
fn open_renormalizes_outdated() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    sql(
        &dest,
        "UPDATE book SET normalizer_version = 0; \
         UPDATE segment SET text_spoken = '旧', normalizer_version = 0; \
         UPDATE segment SET spoken_override = 1 WHERE idx = 0;",
    );
    let p = Project::open(&dest).expect("打开");
    let ch = p.chapters().expect("章")[1].id;
    let segs = p.segments(ch, 0, 10).expect("句子");
    assert_eq!(segs[0].text_spoken, "旧", "人工覆盖的句子不重算");
    assert_eq!(segs[1].text_spoken, "二零二六年三月五日，天气很好。");
    assert_eq!(segs[1].status, aw_project::SegmentStatus::Stale);
    assert_eq!(
        p.book().expect("book").normalizer_version,
        aw_text::NORMALIZER_VERSION
    );
}

#[test]
fn open_incomplete_import_is_corrupt() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    sql(&dest, "UPDATE book SET import_complete = 0;");
    match Project::open(&dest) {
        Err(ProjectError::Corrupt(msg)) => assert!(msg.contains("没有建完"), "{msg}"),
        other => panic!("应报 Corrupt：{:?}", other.err()),
    }
}

/// 导出用的只读连接：读得到章和句子，按主键判断章是否存在，写不进去。
#[test]
fn read_only_connection_reads_and_checks_chapters() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    let rw = Project::open(&dest).expect("打开");
    let ro = Project::open_read_only(&dest).expect("只读打开");
    let chapters = ro.chapters().expect("章");
    assert_eq!(chapters, rw.chapters().expect("章"));
    let first = chapters[0].id;
    assert!(ro.has_chapter(first).expect("查章"));
    assert!(!ro.has_chapter(9_999).expect("查章"));
    assert!(
        ro.set_default_voice_id(Some("x")).is_err(),
        "只读连接不该能写"
    );
}
