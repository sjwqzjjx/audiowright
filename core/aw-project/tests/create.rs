// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 建项目：读回逐字段核对、取消、目标已存在、只读目录、进度。

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use aw_project::{Progress, ProjectError, Structure, create_project};
use aw_text::NORMALIZER_VERSION;
use common::{SAMPLE, create, import, options};
use rusqlite::Connection;

/// idx, para_idx, kind, text_raw, text_spoken, pause_ms, character_id, status
type SegRow = (u32, u32, String, String, String, Option<u32>, i64, String);

fn db(dest: &std::path::Path) -> Connection {
    Connection::open(dest.join("project.sqlite")).expect("打开数据库")
}

#[test]
fn create_and_read_back_fields() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, summary) = create(dir.path(), SAMPLE);
    assert_eq!(summary.title, "书");
    assert_eq!(summary.structure, Structure::Volumes);
    assert_eq!((summary.volume_count, summary.chapter_count), (2, 4));
    assert!(dest.join("source/书.txt").is_file());
    let c = db(&dest);
    let (title, lang, structure, src, nv): (String, String, String, String, u32) = c
        .query_row(
            "SELECT title, language, structure, source_path, normalizer_version FROM book",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .expect("book");
    assert_eq!(
        (title.as_str(), lang.as_str(), structure.as_str()),
        ("书", "zh", "Volumes")
    );
    assert_eq!((src.as_str(), nv), ("source/书.txt", NORMALIZER_VERSION));

    let vols: Vec<(u32, String)> = c
        .prepare("SELECT idx, title FROM volume ORDER BY idx")
        .expect("sql")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(
        vols,
        vec![(0, "第一卷 少年".into()), (1, "第二卷 青年".into())]
    );

    let chapters: Vec<(u32, String, String, bool, Option<i64>)> = c
        .prepare("SELECT idx, title, kind, narrate, volume_id FROM chapter ORDER BY idx")
        .expect("sql")
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let idx: Vec<u32> = chapters.iter().map(|c| c.0).collect();
    assert_eq!(idx, vec![0, 1, 2, 3]);
    assert_eq!(
        (
            chapters[0].1.as_str(),
            chapters[0].2.as_str(),
            chapters[0].3
        ),
        ("内容简介", "Front", false)
    );
    assert_eq!(chapters[0].4, None);
    assert!(chapters[1].4.is_some());
    assert_eq!(chapters[1].2, "Body");

    let narrator: i64 = c
        .query_row("SELECT id FROM character WHERE name = '旁白'", [], |r| {
            r.get(0)
        })
        .expect("旁白");
    let segs: Vec<SegRow> = c
        .prepare(
            "SELECT s.idx, s.para_idx, s.kind, s.text_raw, s.text_spoken, s.pause_ms, s.character_id, s.status \
             FROM segment s JOIN chapter ch ON ch.id = s.chapter_id WHERE ch.idx = 1 ORDER BY s.idx",
        )
        .expect("sql")
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
        })
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let kinds: Vec<&str> = segs.iter().map(|s| s.2.as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "Heading",
            "Narration",
            "Narration",
            "Dialogue",
            "Narration",
            "Pause",
            "Narration"
        ]
    );
    let idxs: Vec<u32> = segs.iter().map(|s| s.0).collect();
    assert_eq!(idxs, (0..7).collect::<Vec<_>>());
    let paras: Vec<u32> = segs.iter().map(|s| s.1).collect();
    assert_eq!(paras, vec![0, 1, 1, 1, 2, 2, 2]);
    assert_eq!(segs[0].3, "第一章 开始");
    assert_eq!(segs[1].3, "2026年3月5日，天气很好。");
    assert_eq!(segs[1].4, "二零二六年三月五日，天气很好。");
    assert_eq!((segs[5].5, segs[5].4.as_str()), (Some(400), ""));
    assert!(segs.iter().all(|s| s.6 == narrator && s.7 == "Pending"));
    let total: u32 = c
        .query_row("SELECT COUNT(*) FROM segment", [], |r| r.get(0))
        .expect("count");
    assert_eq!(total, summary.segment_count);
}

#[test]
fn english_abbreviation_in_chinese_paragraph_kept() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    let spoken: String = db(&dest)
        .query_row(
            "SELECT text_spoken FROM segment WHERE text_raw LIKE '%Dr.%'",
            [],
            |r| r.get(0),
        )
        .expect("句子");
    assert_eq!(spoken, "第三章正文，Dr. 王来了。");
}

#[test]
fn flat_structure_and_language_override() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("flat.awproj");
    let opts = aw_project::CreateOptions {
        structure: Structure::Flat,
        language: Some(aw_text::Lang::En),
    };
    let s =
        create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).expect("建项目");
    assert_eq!(s.structure, Structure::Flat);
    let (structure, lang): (String, String) = db(&dest)
        .query_row("SELECT structure, language FROM book", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .expect("book");
    assert_eq!((structure.as_str(), lang.as_str()), ("Flat", "en"));
}

#[test]
fn cancel_removes_dir() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("书.awproj");
    let cancel = AtomicBool::new(false);
    let result = create_project(
        &book,
        &dest,
        &options(),
        &mut |_| cancel.store(true, Ordering::SeqCst),
        &cancel,
    );
    assert!(matches!(result, Err(ProjectError::Cancelled)));
    assert!(!dest.exists());
}

#[test]
fn existing_dest_errors() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("书.awproj");
    std::fs::create_dir(&dest).expect("预先建目录");
    std::fs::write(dest.join("keep.txt"), "x").expect("写文件");
    let result = create_project(
        &book,
        &dest,
        &options(),
        &mut |_| {},
        &AtomicBool::new(false),
    );
    assert!(matches!(result, Err(ProjectError::AlreadyExists)));
    assert!(dest.join("keep.txt").exists(), "不能覆盖或删除已有目录");
}

#[test]
fn create_in_readonly_dir_errors_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let ro = dir.path().join("ro");
    std::fs::create_dir(&ro).expect("建目录");
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let dest = ro.join("书.awproj");
    let result = create_project(
        &book,
        &dest,
        &options(),
        &mut |_| {},
        &AtomicBool::new(false),
    );
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    assert!(
        matches!(result, Err(ProjectError::PermissionDenied)),
        "{result:?}"
    );
    assert!(!dest.exists());
    let missing_parent = dir.path().join("no/such/书.awproj");
    let result = create_project(
        &book,
        &missing_parent,
        &options(),
        &mut |_| {},
        &AtomicBool::new(false),
    );
    assert!(matches!(result, Err(ProjectError::Io(_))), "{result:?}");
}

#[test]
fn progress_reported_per_chapter() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("书.awproj");
    let mut seen: Vec<Progress> = Vec::new();
    create_project(
        &book,
        &dest,
        &options(),
        &mut |p| seen.push(p),
        &AtomicBool::new(false),
    )
    .expect("建项目");
    assert_eq!(seen.len(), 4);
    assert!(seen.iter().all(|p| p.total_chapters == 4));
    assert_eq!(
        seen.iter().map(|p| p.done_chapters).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert!(seen.windows(2).all(|w| w[0].chars < w[1].chars));
}

#[test]
fn deterministic_segments() {
    let dir = tempfile::tempdir().expect("临时目录");
    let (a, _) = create(dir.path(), SAMPLE);
    let dir2 = tempfile::tempdir().expect("临时目录");
    let (b, _) = create(dir2.path(), SAMPLE);
    let dump = |p: &std::path::Path| -> Vec<(String, String)> {
        db(p)
            .prepare("SELECT text_raw, text_spoken FROM segment ORDER BY id")
            .expect("sql")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("q")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    assert_eq!(dump(&a), dump(&b));
}

fn assert_invalid(book: &aw_import::ImportedBook, dir: &std::path::Path) {
    let dest = dir.join("空.awproj");
    let cancel = AtomicBool::new(false);
    let res = create_project(book, &dest, &options(), &mut |_| {}, &cancel);
    assert!(matches!(res, Err(ProjectError::Invalid(_))), "{res:?}");
    assert!(!dest.exists(), "不应留下项目目录");
}

#[test]
fn create_without_chapters_is_invalid() {
    let dir = tempfile::tempdir().expect("临时目录");
    let mut book = import(dir.path(), SAMPLE);
    book.preview.nodes.clear();
    assert_invalid(&book, dir.path());
}

#[test]
fn create_without_narrated_chapters_is_invalid() {
    let dir = tempfile::tempdir().expect("临时目录");
    let mut book = import(dir.path(), SAMPLE);
    for n in &mut book.preview.nodes {
        n.narrate = false;
    }
    assert_invalid(&book, dir.path());
}

/// 父目录里以 `.书.awproj.partial-` 开头的临时目录。
fn partials(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .expect("读目录")
        .map(|e| e.expect("目录项").path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".书.awproj.partial-"))
        })
        .collect()
}

#[test]
fn create_builds_in_hidden_temp_then_renames() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("书.awproj");
    let cancel = AtomicBool::new(false);
    let mut seen_midway = Vec::new();
    create_project(
        &book,
        &dest,
        &options(),
        &mut |_| seen_midway.push((dest.exists(), partials(dir.path()).len())),
        &cancel,
    )
    .expect("建项目");
    // 建到一半时（此时进程被杀）目标名还不存在，只有隐藏的临时目录
    assert!(!seen_midway.is_empty());
    assert!(
        seen_midway.iter().all(|&(exists, n)| !exists && n == 1),
        "{seen_midway:?}"
    );
    assert!(dest.is_dir());
    assert!(partials(dir.path()).is_empty());
    aw_project::Project::open(&dest).expect("能打开");
}

#[test]
fn create_cleans_stale_partial_of_same_name() {
    let dir = tempfile::tempdir().expect("临时目录");
    let stale = dir.path().join(".书.awproj.partial-dead");
    std::fs::create_dir(&stale).expect("建残留");
    std::fs::write(stale.join("project.sqlite"), b"half").expect("写残留");
    let other = dir.path().join(".别的书.awproj.partial-live");
    std::fs::create_dir(&other).expect("建别人的临时目录");
    let (dest, _) = create(dir.path(), SAMPLE);
    assert!(dest.is_dir());
    assert!(!stale.exists(), "同名残留应清掉");
    assert!(other.exists(), "别的书的临时目录不能动");
}

/// 建库时就用进程内的 WAL 索引：导入途中拔掉外置盘不会让 App 崩溃。
#[test]
fn creating_never_maps_the_wal_index_from_disk() {
    let dir = tempfile::tempdir().expect("临时目录");
    let book = import(dir.path(), SAMPLE);
    let dest = dir.path().join("书.awproj");
    let mut calls = 0;
    let mut check = |_: Progress| {
        calls += 1;
        // 建库先写在同目录的临时文件夹里，找到正在用的那一份
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("读目录")
            .flat_map(|e| {
                std::fs::read_dir(e.expect("目录项").path())
                    .into_iter()
                    .flatten()
            })
            .map(|e| e.expect("文件").file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n == "project.sqlite-wal"), "{names:?}");
        assert!(
            !names.iter().any(|n| n == "project.sqlite-shm"),
            "映射了磁盘文件"
        );
    };
    create_project(
        &book,
        &dest,
        &options(),
        &mut check,
        &AtomicBool::new(false),
    )
    .expect("建项目");
    assert!(calls > 0);
}
