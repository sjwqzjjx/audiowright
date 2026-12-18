// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! TXT / Markdown 导入：解码 → 分行 → 识别标题 → 组段 → 建卷章。

use std::path::Path;

use aw_text::{Lang, detect_lang};

use crate::build::{BookBuilder, BookMeta};
use crate::encoding::decode;
use crate::headings::{Level, heading};
use crate::{ImportError, ImportedBook, SourceFormat};

/// 没有标题时每章约多少字。
const CHUNK_CHARS: u64 = 10_000;
/// 检测全书语言时取开头多少个字符。
const DETECT_SAMPLE_CHARS: usize = 4000;
/// 正文第一个标题之前的文字归到这个前置章。
const PREFACE_TITLE: &str = "正文前";

enum Item {
    Heading(Level, String),
    Para(String),
}

pub fn read(path: &Path, format: SourceFormat) -> Result<ImportedBook, ImportError> {
    let bytes = std::fs::read(path)?;
    let decoded = decode(&bytes);
    let sample: String = decoded.text.chars().take(DETECT_SAMPLE_CHARS).collect();
    let language = detect_lang(&sample, Lang::Zh);
    let items = scan(&decoded.text, language, format);
    let mut builder = BookBuilder::default();
    if let Some(w) = decoded.warning {
        builder.warn(w);
    }
    if items.iter().any(|i| matches!(i, Item::Heading(..))) {
        build_tree(&mut builder, items);
    } else {
        build_chunks(&mut builder, items);
    }
    let title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(builder.finish(BookMeta {
        source_path: path.to_path_buf(),
        format,
        title,
        author: None,
        language,
        cover: None,
    }))
}

/// 逐行扫描。中文每个非空行是一段；英文按空行或缩进分段，硬换行的行拼成一段。
fn scan(text: &str, lang: Lang, format: SourceFormat) -> Vec<Item> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut items = Vec::new();
    let mut current: Option<String> = None;
    let flush = |items: &mut Vec<Item>, cur: &mut Option<String>| {
        if let Some(p) = cur.take() {
            items.push(Item::Para(p));
        }
    };
    for line in normalized.lines() {
        let trimmed = line.trim_matches(|c: char| c.is_whitespace());
        if trimmed.is_empty() {
            flush(&mut items, &mut current);
            continue;
        }
        if let Some((level, title)) = heading(line) {
            flush(&mut items, &mut current);
            items.push(Item::Heading(level, title));
            continue;
        }
        let body = strip_markdown(trimmed, format);
        let indented = line.starts_with(|c: char| c.is_whitespace());
        match (&mut current, lang) {
            (Some(p), Lang::En) if !indented => {
                p.push(' ');
                p.push_str(&body);
            }
            _ => {
                flush(&mut items, &mut current);
                current = Some(body);
            }
        }
    }
    flush(&mut items, &mut current);
    items
}

fn strip_markdown(line: &str, format: SourceFormat) -> String {
    if format == SourceFormat::Markdown {
        line.trim_start_matches('#').trim().to_string()
    } else {
        line.to_string()
    }
}

/// 有标题：识别出两级就建卷 → 章；只有一级就全当章。
fn build_tree(builder: &mut BookBuilder, items: Vec<Item>) {
    let has_vol = items
        .iter()
        .any(|i| matches!(i, Item::Heading(Level::Volume, _)));
    let has_ch = items
        .iter()
        .any(|i| matches!(i, Item::Heading(Level::Chapter, _)));
    let two_levels = has_vol && has_ch;
    let mut volume: Option<(u32, String)> = None;
    let mut chapter: Option<String> = None;
    let mut paras: Vec<String> = Vec::new();
    for item in items {
        match item {
            Item::Para(p) => paras.push(p),
            Item::Heading(level, title) => {
                close_chapter(builder, &volume, chapter.take(), std::mem::take(&mut paras));
                if two_levels && level == Level::Volume {
                    volume = Some((builder.add_volume(&title, None, None), title));
                } else {
                    chapter = Some(title);
                }
            }
        }
    }
    close_chapter(builder, &volume, chapter, paras);
}

/// 结束当前章。标题之前就有正文时：卷下还没有章就用卷名建章（计划 R3），否则建“正文前”前置章。
fn close_chapter(
    builder: &mut BookBuilder,
    volume: &Option<(u32, String)>,
    title: Option<String>,
    paras: Vec<String>,
) {
    let parent = volume.as_ref().map(|(id, _)| *id);
    match (title, volume) {
        (Some(t), _) => {
            builder.add_chapter(&t, parent, None, paras);
        }
        (None, _) if paras.is_empty() => {}
        (None, Some((id, vt))) if !builder.has_children(*id) => {
            builder.add_chapter(vt, parent, None, paras);
        }
        (None, _) => {
            let id = builder.add_chapter(PREFACE_TITLE, parent, None, paras);
            builder.mark_front(id);
        }
    }
}

/// 没有任何标题：按段落边界每约 1 万字切一章。
fn build_chunks(builder: &mut BookBuilder, items: Vec<Item>) {
    let mut paras = Vec::new();
    let mut chars = 0;
    let mut n = 0;
    for item in items {
        if let Item::Para(p) = item {
            chars += crate::classify::char_count(&p);
            paras.push(p);
            if chars >= CHUNK_CHARS {
                n += 1;
                builder.add_chapter(
                    &format!("第 {n} 部分"),
                    None,
                    None,
                    std::mem::take(&mut paras),
                );
                chars = 0;
            }
        }
    }
    if !paras.is_empty() {
        n += 1;
        builder.add_chapter(&format!("第 {n} 部分"), None, None, paras);
    }
    if n > 0 {
        builder.warn("没有识别到章节标题，已按每约 1 万字切分，请在预览里检查");
    }
}
