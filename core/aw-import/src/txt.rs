// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! TXT / Markdown 导入：解码 → 分行 → 识别标题 → 组段 → 建卷章。

use std::path::Path;

use aw_text::{Lang, detect_lang};

use crate::build::{BookBuilder, BookMeta};
use crate::encoding::decode;
use crate::headings::{Level, heading, next_heading};
use crate::numbering::{chapter_number, gap_warning};
use crate::{ImportError, ImportedBook, SourceFormat};

/// 没有标题时每章约多少字。
const CHUNK_CHARS: u64 = 10_000;
/// 检测全书语言时取开头多少个字符。
const DETECT_SAMPLE_CHARS: usize = 4000;
/// 正文第一个标题之前的文字归到这个前置章。
const PREFACE_TITLE: &str = "正文前";

pub(crate) enum Item {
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
    if let Some(w) = gap_warning(chapter_titles(&items)) {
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

/// 后面跟着正文的章标题。没有正文的是目录行，不会成为章。
fn chapter_titles(items: &[Item]) -> impl Iterator<Item = &str> {
    items.windows(2).filter_map(|w| match w {
        [Item::Heading(Level::Chapter, title), Item::Para(_)] => Some(title.as_str()),
        _ => None,
    })
}

/// 文件里至少这么大比例的非空行是“段首”（前面是空行或本行有缩进）时，认为它用空行 / 缩进分段，
/// 其余的行是硬换行的续行；否则每行就是一段。
const PARAGRAPH_MARKER_RATIO: usize = 5; // 1/5 = 20%

/// 逐行扫描。段落边界是空行或缩进（设计 §5.2）；文件里几乎没有这两种标记时每行一段。
/// 续行拼回上一行：中文直接相连，英文和数字之间加空格。
fn scan(text: &str, lang: Lang, format: SourceFormat) -> Vec<Item> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let joins_lines = uses_paragraph_markers(&normalized);
    let mut items = Vec::new();
    let mut current: Option<String> = None;
    let mut after_blank = true;
    let mut last_number = None;
    let flush = |items: &mut Vec<Item>, cur: &mut Option<String>| {
        if let Some(p) = cur.take() {
            items.push(Item::Para(p));
        }
    };
    for line in normalized.lines() {
        let trimmed = line.trim_matches(|c: char| c.is_whitespace());
        if trimmed.is_empty() {
            flush(&mut items, &mut current);
            after_blank = true;
            continue;
        }
        let starts_para = after_blank || line.starts_with(|c: char| c.is_whitespace());
        after_blank = false;
        if let Some((level, title)) = heading(line).or_else(|| next_heading(line, last_number)) {
            flush(&mut items, &mut current);
            last_number = chapter_number(&title).or(last_number);
            items.push(Item::Heading(level, title));
            continue;
        }
        let body = strip_markdown(trimmed, format);
        match &mut current {
            Some(p) if joins_lines && !starts_para => join_line(p, &body, lang),
            _ => {
                flush(&mut items, &mut current);
                current = Some(body);
            }
        }
    }
    flush(&mut items, &mut current);
    items
}

/// 统计正文行（不含标题行）里有多少是段首：前面真有空行，或本行有缩进。
fn uses_paragraph_markers(text: &str) -> bool {
    let mut lines = 0usize;
    let mut markers = 0usize;
    let mut after_blank = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            after_blank = true;
            continue;
        }
        if heading(line).is_none() {
            lines += 1;
            if after_blank || line.starts_with(|c: char| c.is_whitespace()) {
                markers += 1;
            }
        }
        after_blank = false;
    }
    lines > 0 && markers * PARAGRAPH_MARKER_RATIO >= lines && markers < lines
}

fn join_line(p: &mut String, next: &str, lang: Lang) {
    let ascii_edge = p
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && next
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '(');
    if lang == Lang::En || ascii_edge {
        p.push(' ');
    }
    p.push_str(next);
}

fn strip_markdown(line: &str, format: SourceFormat) -> String {
    if format == SourceFormat::Markdown {
        line.trim_start_matches('#').trim().to_string()
    } else {
        line.to_string()
    }
}

/// 有标题：识别出两级就建卷 → 章；只有一级就全当章。
pub(crate) fn build_tree(builder: &mut BookBuilder, items: Vec<Item>) {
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
pub(crate) fn build_chunks(builder: &mut BookBuilder, items: Vec<Item>) {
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
