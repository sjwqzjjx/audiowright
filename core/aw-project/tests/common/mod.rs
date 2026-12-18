// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试辅助：写一本小 TXT、导入、建项目。

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use aw_import::{ImportedBook, open_source};
use aw_project::{CreateOptions, ProjectSummary, Structure, create_project};

/// 两卷三章；第一卷前有“内容简介”。正文含对话、数字和停顿标记。
pub const SAMPLE: &str = "内容简介\n这是一本测试书。\n\
第一卷 少年\n\
第一章 开始\n\
\u{3000}\u{3000}2026年3月5日，天气很好。他说：“走吧。”\n\
\u{3000}\u{3000}甲。[pause 400ms]乙。\n\
第二章 继续\n\
\u{3000}\u{3000}第二章正文。\n\
第二卷 青年\n\
第三章 结束\n\
\u{3000}\u{3000}第三章正文，Dr. 王来了。\n";

pub fn import(dir: &Path, text: &str) -> ImportedBook {
    let path = dir.join("书.txt");
    std::fs::write(&path, text).expect("写 TXT");
    open_source(&path).expect("导入")
}

pub fn options() -> CreateOptions {
    CreateOptions {
        structure: Structure::Volumes,
        language: None,
    }
}

pub fn create(dir: &Path, text: &str) -> (PathBuf, ProjectSummary) {
    let book = import(dir, text);
    let dest = dir.join("书.awproj");
    let cancel = AtomicBool::new(false);
    let summary = create_project(&book, &dest, &options(), &mut |_| {}, &cancel).expect("建项目");
    (dest, summary)
}
