// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 工程所在的磁盘被强行拔掉：要得到可提示的错误，不能让进程崩溃（SIGBUS）。
//! 用磁盘映像模拟，子进程持有工程，父进程强制卸载。
#![cfg(target_os = "macos")]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aw_project::{Project, ProjectError};

const VOLUME: &str = "AW_TEST_UNPLUG_VOLUME";
const BOOK: &str = "第1章 标题\n\u{3000}\u{3000}夜深了。\n\u{3000}\u{3000}外面下着雨。\n";

fn hdiutil(args: &[&str]) {
    let out = Command::new("/usr/bin/hdiutil")
        .args(args)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "hdiutil {args:?}：{log}");
}

/// 挂载点在临时目录里；测试失败时也卸载。
struct Volume(PathBuf);

impl Volume {
    fn mount(dir: &Path, fs: &str) -> Self {
        let (image, point) = (dir.join("disk.dmg"), dir.join("volume"));
        std::fs::create_dir(&point).unwrap();
        let (image, at) = (image.to_str().unwrap(), point.to_str().unwrap());
        hdiutil(&["create", "-size", "40m", "-fs", fs, "-volname", "aw", image]);
        hdiutil(&["attach", "-nobrowse", "-mountpoint", at, image]);
        Self(point)
    }

    fn detach(&self) {
        hdiutil(&["detach", "-force", self.0.to_str().unwrap()]);
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&self.0)
            .output();
    }
}

fn edit(p: &Project) -> Result<(), ProjectError> {
    let ch = p.chapters()?[0].id;
    let id = p.segments(ch, 0, 10)?[1].id;
    p.set_spoken_text(id, "改过。")
}

/// 只由下面的测试拉起。
#[test]
#[ignore = "由 pulling_the_disk… 作为子进程运行"]
fn holder() {
    let Some(volume) = std::env::var_os(VOLUME) else {
        return;
    };
    let (path, _) = common::create(Path::new(&volume), BOOK);
    let (ui, renderer) = (Project::open(&path).unwrap(), Project::open(&path).unwrap());
    let reader = Project::open_read_only(&path).unwrap();
    edit(&ui).unwrap();
    edit(&renderer).unwrap();
    reader.chapters().unwrap();
    println!("\n就绪");
    std::io::stdin()
        .lock()
        .read_line(&mut String::new())
        .unwrap();
    for p in [&ui, &renderer] {
        let e = p.explain(&edit(p).unwrap_err());
        assert!(e.is_storage(), "{e:?}");
    }
    // 已经缓存在内存里的页还读得到，只要不崩
    let _ = reader.chapters();
    assert!(Project::open(&path).is_err());
    drop((ui, renderer, reader));
}

#[test]
fn pulling_the_disk_gives_an_error_instead_of_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    // 外置盘常见的两种格式
    for fs in ["APFS", "ExFAT"] {
        let dir = dir.path().join(fs);
        std::fs::create_dir(&dir).unwrap();
        let volume = Volume::mount(&dir, fs);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "holder", "--ignored", "--nocapture"])
            .env(VOLUME, &volume.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = lines.any(|l| l.unwrap() == "就绪");
        if fs == "APFS" {
            // 别的进程同时打开会被拒绝，不会各自维护一份索引把库写坏
            let path = volume.0.join("书.awproj");
            let e = Project::open(&path).err().expect("两个进程同时打开了工程");
            assert!(e.to_string().contains("占用"), "{e}");
        }
        if ready {
            volume.detach();
        }
        child.stdin.take().unwrap().write_all(b"\n").unwrap();
        let rest: Vec<_> = lines.map_while(Result::ok).collect();
        let status = child.wait().unwrap();
        assert!(
            ready && status.success(),
            "{fs}：{status}\n{}",
            rest.join("\n")
        );
    }
}

/// 索引放在进程内存里，盘上没有会被映射的 -shm；同一进程多个连接照常并发读写。
#[test]
fn wal_index_is_not_mapped_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), BOOK);
    let ui = Project::open(&path).unwrap();
    edit(&ui).unwrap();
    let shm = path.join("project.sqlite-shm");
    assert!(!shm.exists(), "WAL 索引仍然映射磁盘文件");
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let writer = Project::open(&path).unwrap();
                let reader = Project::open_read_only(&path).unwrap();
                for _ in 0..50 {
                    edit(&writer).unwrap();
                    reader.chapters().unwrap();
                }
            });
        }
    });
    assert!(!shm.exists());
    let ch = ui.chapters().unwrap()[0].id;
    let rev = ui
        .candidate(ui.segments(ch, 0, 10).unwrap()[1].id)
        .unwrap()
        .rev;
    assert_eq!(rev, 201, "有写入丢失");
}

/// 旧版本崩溃后留下的 -wal 和 -shm：没合并的改动要找回来，残留的索引不能误用。
#[test]
fn leftovers_of_a_crashed_older_version_are_recovered() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), BOOK);
    let copy = dir.path().join("拷贝.awproj");
    std::fs::create_dir(&copy).unwrap();
    {
        let old = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
        old.execute_batch("PRAGMA wal_autocheckpoint=0; UPDATE book SET title='没合并的书名'")
            .unwrap();
        for name in ["project.sqlite", "project.sqlite-wal", "project.sqlite-shm"] {
            std::fs::copy(path.join(name), copy.join(name)).unwrap();
        }
    }
    let p = Project::open(&copy).unwrap();
    assert_eq!(p.summary().unwrap().title, "没合并的书名");
    edit(&p).unwrap();
    drop(p);
    // 反过来，旧版本（默认方式）也能接着打开
    let old = rusqlite::Connection::open(copy.join("project.sqlite")).unwrap();
    let n: i64 = old
        .query_row(
            "SELECT count(*) FROM segment WHERE text_spoken='改过。'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}
