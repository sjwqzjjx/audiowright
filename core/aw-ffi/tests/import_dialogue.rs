// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导入预览的引号台词统计（向导据此推荐单人朗读 / 多人演播）。

use aw_ffi::ImportSession;

fn open(dir: &std::path::Path, text: &str) -> std::sync::Arc<ImportSession> {
    let path = dir.join("书.txt");
    std::fs::write(&path, text).expect("写 TXT");
    ImportSession::open(path.to_string_lossy().into_owned()).expect("打开")
}

#[test]
fn counts_quoted_dialogue_in_narrated_chapters() {
    let dir = tempfile::tempdir().expect("临时目录");
    let s = open(
        dir.path(),
        "第一章 开始\n甲说：“你好。”\n乙点头。\n“走吧！”丙说。\n第二章 继续\n丁。\n",
    );
    let stats = s.dialogue_stats();
    assert_eq!(stats.dialogue_segments, 2);
    // 只数文字（不数标点和引号）：你好、走吧
    assert_eq!(stats.dialogue_chars, 4);
    assert!(stats.total_chars > stats.dialogue_chars);
}

#[test]
fn skips_chapters_not_narrated() {
    let dir = tempfile::tempdir().expect("临时目录");
    let s = open(dir.path(), "第一章 开始\n“你好。”\n第二章 继续\n“再见。”\n");
    let all = s.dialogue_stats();
    let second = s
        .preview()
        .nodes
        .iter()
        .filter(|n| n.title.contains("第二章"))
        .map(|n| n.id)
        .next()
        .expect("第二章");
    s.set_narrate(second, false).expect("不朗读");
    let after = s.dialogue_stats();
    assert_eq!(all.dialogue_segments, 2);
    assert_eq!(after.dialogue_segments, 1);
}

#[test]
fn plain_prose_has_no_dialogue() {
    let dir = tempfile::tempdir().expect("临时目录");
    let s = open(
        dir.path(),
        "第一章 概论\n本章介绍基本概念。\n第二章 方法\n这里说明方法。\n",
    );
    let stats = s.dialogue_stats();
    assert_eq!(stats.dialogue_segments, 0);
    assert_eq!(stats.dialogue_chars, 0);
}
