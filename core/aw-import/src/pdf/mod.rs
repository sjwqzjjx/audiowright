// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! PDF 组装（设计 §10.1）：App 用 PDFKit 抽出每页文字、书签（outline）和元数据，这里组装成卷章。
//!
//! 1. 没有文字层（扫描件）→ 中文报错；
//! 2. 去页眉页脚和页码（`lines`）；
//! 3. 有书签：每个书签定位到页内标题所在行（找不到就页首），插入锚点，走 EPUB 同一套“目录 → 卷章”；
//!    没有书签：合成段落后按 TXT 的标题规则建卷章（连续的“标题 + 页码”目录条目不当标题）。

mod lines;
mod paragraphs;

use std::path::Path;
use std::sync::LazyLock;

use aw_text::{Lang, detect_lang};
use regex::Regex;

use crate::build::{BookBuilder, BookMeta};
use crate::epub::assemble::flatten;
use crate::epub::collect::{Collector, emit};
use crate::epub::toc::{MAX_TOC_DEPTH, TocEntry};
use crate::epub::xhtml::Block;
use crate::headings::heading;
use crate::txt::{Item, build_chunks, build_tree};
use crate::{ImportError, ImportedBook, SourceFormat};
use lines::{clean_pages, squash};
use paragraphs::{Paragraphs, typical_len};

/// PDFKit 抽出的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfExtract {
    /// 每页的文字，行之间用 `\n`。
    pub pages: Vec<String>,
    /// 书签，先序排列。
    pub outline: Vec<PdfOutlineEntry>,
    pub title: Option<String>,
    pub author: Option<String>,
}

/// 一个书签：标题、指向的页（从 0 起）、深度（从 0 起）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfOutlineEntry {
    pub title: String,
    pub page_index: u32,
    pub depth: u32,
}

const NO_TEXT_LAYER: &str = "这个 PDF 没有文字层（可能是扫描件），暂不支持";
/// 平均每页至少这么多个非空白字符才算有文字层。
const MIN_CHARS_PER_PAGE: usize = 2;
/// 一页至少这么多个非空白字符才算“有文字的页”（扫描页通常 0 字，最多带个页码）。
const MIN_TEXT_PAGE_CHARS: usize = 4;
/// 有文字的页少于这个比例（百分比）时，当作扫描件。
const MIN_TEXT_PAGE_PERCENT: usize = 20;
/// 完全没有文字的页超过这个比例（百分比）且至少这么多页时给警告。
const BLANK_PAGE_WARN_PERCENT: usize = 20;
const MIN_BLANK_PAGES_TO_WARN: usize = 3;
/// 书签标题前缀匹配只在页首这么多行里做（之外要求这一行像标题）。
const PREFIX_MATCH_TOP_LINES: usize = 3;
/// 书签标题最多跨这么多行。
const MAX_TITLE_LINES: usize = 3;
/// 整本书当作一个文档时的名字（锚点 href 的基准）。
const DOC: &str = "book.pdf";
const DETECT_SAMPLE_CHARS: usize = 4000;

/// 组装 PDFKit 的抽取结果。意外 panic 转成中文错误；一章正文都没有时报错。
pub fn import_pdf_extracted(
    source_path: &Path,
    extract: &PdfExtract,
) -> Result<ImportedBook, ImportError> {
    crate::guarded(|| crate::require_chapters(assemble(source_path, extract)?))
}

fn assemble(source_path: &Path, extract: &PdfExtract) -> Result<ImportedBook, ImportError> {
    let page_count = extract.pages.len();
    let counts: Vec<usize> = extract
        .pages
        .iter()
        .map(|p| p.chars().filter(|c| !c.is_whitespace()).count())
        .collect();
    let chars: usize = counts.iter().sum();
    let text_pages = counts.iter().filter(|&&n| n >= MIN_TEXT_PAGE_CHARS).count();
    // 平均字数太少，或者有文字的页太少（只有版权页带文字的扫描件）：当作没有文字层。
    if page_count == 0
        || chars < page_count * MIN_CHARS_PER_PAGE
        || text_pages * 100 < page_count * MIN_TEXT_PAGE_PERCENT
    {
        return Err(ImportError::Unsupported(NO_TEXT_LAYER.into()));
    }
    let mut builder = BookBuilder::default();
    let blank = counts.iter().filter(|&&n| n == 0).count();
    if blank >= MIN_BLANK_PAGES_TO_WARN && blank * 100 > page_count * BLANK_PAGE_WARN_PERCENT {
        builder.warn(format!(
            "有 {blank} 页没有文字（可能是扫描页或整页插图），这些页的内容没有导入"
        ));
    }
    let outline: Vec<&PdfOutlineEntry> = extract
        .outline
        .iter()
        .filter(|o| !o.title.trim().is_empty())
        .filter(|o| {
            let ok = (o.page_index as usize) < page_count;
            if !ok {
                builder.warn(format!("书签“{}”指向不存在的页，已忽略", o.title.trim()));
            }
            ok
        })
        .collect();
    let titles: Vec<String> = outline.iter().map(|o| o.title.clone()).collect();
    let pages = clean_pages(&extract.pages, &titles);
    let typical = typical_len(pages.iter().flatten());
    let sample = if outline.is_empty() {
        by_headings(&pages, typical, &mut builder)
    } else {
        by_outline(&pages, &outline, typical, &mut builder)
    };
    let language = detect_lang(&sample, Lang::Zh);
    let title = clean_meta(&extract.title).unwrap_or_else(|| {
        source_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    Ok(builder.finish(BookMeta {
        source_path: source_path.to_path_buf(),
        format: SourceFormat::Pdf,
        title,
        author: clean_meta(&extract.author),
        language,
        cover: None,
    }))
}

fn clean_meta(v: &Option<String>) -> Option<String> {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 书签在页内的位置：从第 `line` 行开始，前 `consumed` 行是标题本身（不进正文）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cut {
    page: usize,
    line: usize,
    consumed: usize,
}

/// 依次定位每个书签（页号已检查在范围内）。同一页上的多个书签按顺序往后找。
fn locate(pages: &[Vec<String>], outline: &[&PdfOutlineEntry]) -> Vec<Cut> {
    let mut cuts: Vec<Cut> = Vec::with_capacity(outline.len());
    for o in outline {
        let page = o.page_index as usize;
        let from = cuts
            .last()
            .filter(|c| c.page == page)
            .map_or(0, |c| c.line + c.consumed);
        let target = squash(&o.title);
        let found = (from..pages[page].len()).find_map(|i| title_at(&pages[page], i, &target));
        let (line, consumed) = found.unwrap_or((from, 0));
        cuts.push(Cut {
            page,
            line,
            consumed,
        });
    }
    cuts
}

/// 第 `i` 行起的 1–3 行拼起来正好是标题 → (i, 行数)；第 `i` 行以标题开头 → (i, 0)。
/// 前缀匹配只在页首几行、或这一行本身像标题时才算（书签标题很短时，正文里到处都能前缀匹配上）。
fn title_at(lines: &[String], i: usize, target: &str) -> Option<(usize, usize)> {
    let first = squash(&lines[i]);
    if first.is_empty() || target.is_empty() {
        return None;
    }
    if first.starts_with(target)
        && first != target
        && (i < PREFIX_MATCH_TOP_LINES || heading(&lines[i]).is_some())
    {
        return Some((i, 0));
    }
    let mut joined = String::new();
    for (n, line) in lines.iter().enumerate().skip(i).take(MAX_TITLE_LINES) {
        joined.push_str(&squash(line));
        if joined == target {
            return Some((i, n - i + 1));
        }
        if !target.starts_with(&joined) {
            return None;
        }
    }
    None
}

fn anchor(i: usize) -> String {
    format!("pdf-{i}")
}

/// 书签 → 目录树（按深度）。
fn toc_tree(outline: &[&PdfOutlineEntry]) -> Vec<TocEntry> {
    let mut roots: Vec<TocEntry> = Vec::new();
    for (i, o) in outline.iter().enumerate() {
        let entry = TocEntry {
            title: o.title.trim().to_string(),
            href: Some(format!("#{}", anchor(i))),
            children: Vec::new(),
        };
        let mut level = &mut roots;
        for _ in 0..(o.depth as usize).min(MAX_TOC_DEPTH) {
            if level.is_empty() {
                break;
            }
            let last = level.len() - 1;
            level = &mut level[last].children;
        }
        level.push(entry);
    }
    roots
}

fn by_outline(
    pages: &[Vec<String>],
    outline: &[&PdfOutlineEntry],
    typical: usize,
    builder: &mut BookBuilder,
) -> String {
    let cuts = locate(pages, outline);
    let mut paras = Paragraphs::new(typical);
    for (p, lines) in pages.iter().enumerate() {
        let mut skip = 0usize;
        for (l, line) in lines.iter().enumerate() {
            for (i, c) in cuts.iter().enumerate() {
                if c.page == p && c.line == l {
                    paras.insert(Block::Anchor(anchor(i)));
                    skip = skip.max(c.consumed);
                }
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            paras.line(line);
        }
        // 书签指向页尾之后（空页）：放在页尾
        for (i, c) in cuts.iter().enumerate() {
            if c.page == p && c.line >= lines.len() {
                paras.insert(Block::Anchor(anchor(i)));
            }
        }
    }
    paras.flush();
    let toc = toc_tree(outline);
    let plan = flatten(&toc);
    let mut collector = Collector::new(&plan, DOC);
    collector.start_file(DOC);
    let anchors = collector.anchors_in(DOC);
    for block in paras.out {
        let keep = !matches!(&block, Block::Anchor(id) if !anchors.contains(id));
        if keep {
            collector.push(DOC, block);
        }
    }
    let (collected, preface) = collector.finish();
    let sample = sample(collected.iter().flat_map(|c| &c.paragraphs));
    emit(builder, &plan, collected, preface, &mut |_| None);
    sample
}

/// 末尾是页码、前面有文字的标题行（“第一章 风起 …… 1”）。
static TOC_TRAIL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(.*\D)[\s.·…⋯．—_\-]+\d{1,4}$").ok());

fn by_headings(pages: &[Vec<String>], typical: usize, builder: &mut BookBuilder) -> String {
    let mut paras = Paragraphs::new(typical);
    for line in pages.iter().flatten() {
        paras.line(line);
    }
    paras.flush();
    let texts: Vec<String> = paras
        .out
        .into_iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p),
            _ => None,
        })
        .collect();
    let toc_like: Vec<bool> = texts
        .iter()
        .map(|t| heading(t).is_some() && TOC_TRAIL.as_ref().is_some_and(|re| re.is_match(t)))
        .collect();
    let in_toc_run = |i: usize| {
        toc_like[i] && ((i > 0 && toc_like[i - 1]) || toc_like.get(i + 1).copied().unwrap_or(false))
    };
    let sample = sample(texts.iter());
    let items: Vec<Item> = texts
        .into_iter()
        .enumerate()
        .map(|(i, t)| match heading(&t) {
            Some((level, title)) if !in_toc_run(i) => Item::Heading(level, title),
            _ => Item::Para(t),
        })
        .collect();
    if items.iter().any(|i| matches!(i, Item::Heading(..))) {
        build_tree(builder, items);
    } else {
        build_chunks(builder, items);
    }
    sample
}

fn sample<'a>(paras: impl Iterator<Item = &'a String>) -> String {
    let mut s = String::new();
    for p in paras {
        if s.chars().count() >= DETECT_SAMPLE_CHARS {
            break;
        }
        s.push_str(p);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn title_spanning_two_lines() {
        let l = lines(&["Chapter 1", "The Bank", "Body text."]);
        assert_eq!(
            title_at(&l, 0, &squash("Chapter 1: The Bank")),
            Some((0, 2))
        );
        assert_eq!(title_at(&l, 2, &squash("Chapter 1: The Bank")), None);
        let l = lines(&["第一章 风起 云涌"]);
        assert_eq!(title_at(&l, 0, &squash("第一章")), Some((0, 0)));
    }

    #[test]
    fn short_outline_title_does_not_prefix_match_body_lines() {
        let l = lines(&[
            "风从山那边吹过来。",
            "小镇醒了。",
            "阿青站在码头上。",
            "船慢慢靠岸。",
            "1984年的夏天很热。",
        ]);
        assert_eq!(title_at(&l, 4, &squash("1")), None);
        // 页首或像标题的行仍然可以前缀匹配
        let l = lines(&["正文。", "正文。", "正文。", "第二章 云涌 起风了"]);
        assert_eq!(title_at(&l, 3, &squash("第二章")), Some((3, 0)));
    }

    #[test]
    fn outline_depth_tree() {
        let e = |t: &str, d| PdfOutlineEntry {
            title: t.into(),
            page_index: 0,
            depth: d,
        };
        let entries = [
            e("卷一", 0),
            e("章一", 1),
            e("节", 2),
            e("章二", 1),
            e("卷二", 0),
        ];
        let refs: Vec<&PdfOutlineEntry> = entries.iter().collect();
        let tree = toc_tree(&refs);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[0].children[0].children.len(), 1);
    }
}
