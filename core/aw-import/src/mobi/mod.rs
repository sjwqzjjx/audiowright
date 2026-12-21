// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! MOBI / AZW3 导入（设计 §10.1）：自写的最小读取器（PDB、PalmDOC、INDX、KF8 重组）。
//! 取出 HTML 后在目录指向的位置插入锚点，交给 EPUB 同一套 XHTML → 段落、目录 → 卷章的逻辑。
//! 没有目录时按 h1–h3 标签切章。

mod header;
mod indx;
mod kf8;
mod palmdoc;
mod pdb;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use aw_text::{Lang, detect_lang};
use regex::bytes::Regex;

use crate::build::{BookBuilder, BookMeta};
use crate::epub::assemble::flatten;
use crate::epub::collect::{Collector, emit};
use crate::epub::kind_of;
use crate::epub::path::Location;
use crate::epub::toc::{MAX_TOC_DEPTH, TocEntry};
use crate::epub::xhtml::{self, Block};
use crate::headings::Level;
use crate::txt::{Item, build_chunks, build_tree};
use crate::{ChapterKind, ImportError, ImportedBook, SourceFormat};
use header::{COMPRESSION_HUFF, COMPRESSION_NONE, COMPRESSION_PALMDOC, Header, decode};
use pdb::{Pdb, corrupt};

/// 整本书当作一个 HTML 文档时的文件名（目录 href 的基准）。
const DOC: &str = "book.html";
/// 检测语言用的正文样本长度。
const DETECT_SAMPLE_CHARS: usize = 4000;

const TOPAZ: &str = "这是旧版 Kindle Topaz 格式（.azw），暂不支持；请换用 EPUB、MOBI 或 AZW3";
const HUFF: &str = "暂不支持此压缩方式（HUFF/CDIC）；请先转换成 EPUB 或 AZW3 再导入";

/// 读哪一部分：组合文件（MOBI6 + KF8）默认读 KF8；测试里可以强制只读 MOBI6。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Auto,
    Mobi6Only,
}

pub(crate) fn read(path: &Path) -> Result<ImportedBook, ImportError> {
    let data = std::fs::read(path)?;
    read_bytes(path, &data, Mode::Auto)
}

/// 目录项（NCX）：标题、深度、父项、在 HTML 字节里的位置。
struct NcxEntry {
    title: String,
    depth: u32,
    parent: Option<usize>,
    pos: usize,
}

/// 选定要读的那部分：起始记录号和它的头。
struct Section {
    base: usize,
    header: Header,
}

pub(crate) fn read_bytes(
    path: &Path,
    data: &[u8],
    mode: Mode,
) -> Result<ImportedBook, ImportError> {
    if data.starts_with(b"TPZ") {
        return Err(ImportError::Unsupported(TOPAZ.into()));
    }
    let pdb = Pdb::parse(data)?;
    let h0 = Header::parse(pdb.record(0).ok_or_else(|| corrupt("缺少 record0"))?)?;
    check(&h0)?;
    let section = choose_section(&pdb, &h0, mode)?;
    let mut builder = BookBuilder::default();
    let raw = text(&pdb, &section)?;
    let (html, ncx) = if section.header.is_kf8() {
        kf8_html(&pdb, &section, raw, &mut builder)?
    } else {
        let html = if pdb.is_textread() {
            plain_to_html(&raw)
        } else {
            raw
        };
        let ncx = read_ncx(&pdb, &section, None, &mut builder);
        (html, ncx)
    };
    let guide = guide_positions(&html);
    let positions: BTreeSet<usize> = ncx
        .iter()
        .map(|e| e.pos)
        .chain(guide.iter().map(|g| g.0))
        .collect();
    let html = decode(&insert_anchors(&html, &positions), section.header.is_utf8());
    let toc = toc_tree(&ncx);
    let mut read_image = |src: &str| image(&pdb, &h0, src);
    let paragraphs = if toc.is_empty() {
        split_by_headings(&html, &mut builder)
    } else {
        let landmarks: Vec<(Location, ChapterKind)> = guide
            .iter()
            .map(|(pos, kind)| ((DOC.to_string(), Some(anchor_id(*pos))), *kind))
            .collect();
        build_from_toc(&html, &toc, &landmarks, &mut builder, &mut read_image)
    };
    let exth =
        |f: fn(&header::Exth) -> Option<String>| f(&section.header.exth).or_else(|| f(&h0.exth));
    let language = exth(|e| e.language.clone())
        .as_deref()
        .and_then(Lang::from_code)
        .unwrap_or_else(|| detect_lang(&paragraphs, Lang::Zh));
    let cover = cover(&pdb, &h0);
    let title = exth(|e| e.title.clone())
        .or_else(|| section.header.full_name.clone())
        .or_else(|| h0.full_name.clone())
        .unwrap_or_else(|| file_stem(path));
    Ok(builder.finish(BookMeta {
        source_path: path.to_path_buf(),
        format: format_of(path),
        title,
        author: exth(|e| e.author.clone()),
        language,
        cover,
    }))
}

fn check(h: &Header) -> Result<(), ImportError> {
    if h.encryption != 0 {
        return Err(ImportError::Protected);
    }
    match h.compression {
        COMPRESSION_NONE | COMPRESSION_PALMDOC => Ok(()),
        COMPRESSION_HUFF => Err(ImportError::Unsupported(HUFF.into())),
        other => Err(corrupt(&format!("未知的压缩方式（{other}）"))),
    }
}

fn choose_section(pdb: &Pdb<'_>, h0: &Header, mode: Mode) -> Result<Section, ImportError> {
    let first = || Section {
        base: 0,
        header: h0.clone(),
    };
    if h0.is_kf8() || mode == Mode::Mobi6Only {
        return Ok(first());
    }
    let Some(base) = h0.exth.kf8_boundary.map(|b| b as usize) else {
        return Ok(first());
    };
    let Some(header) = pdb.record(base).and_then(|r| Header::parse(r).ok()) else {
        return Ok(first());
    };
    if !header.is_kf8() {
        return Ok(first());
    }
    check(&header)?;
    Ok(Section { base, header })
}

/// 解压正文记录并拼起来。
fn text(pdb: &Pdb<'_>, s: &Section) -> Result<Vec<u8>, ImportError> {
    let h = &s.header;
    let mut out = Vec::new();
    for i in 1..=usize::from(h.record_count) {
        let rec = pdb
            .record(s.base + i)
            .ok_or_else(|| corrupt("正文记录缺失"))?;
        let rec = palmdoc::strip_trailing(rec, h.extra_flags);
        if h.compression == COMPRESSION_PALMDOC {
            out.extend(palmdoc::decompress(rec)?);
        } else {
            out.extend_from_slice(rec);
        }
    }
    out.truncate(h.text_length as usize);
    Ok(out)
}

fn kf8_html(
    pdb: &Pdb<'_>,
    s: &Section,
    mut raw: Vec<u8>,
    builder: &mut BookBuilder,
) -> Result<(Vec<u8>, Vec<NcxEntry>), ImportError> {
    let h = &s.header;
    if let Some(end) = h
        .fdst_index
        .and_then(|i| pdb.record(s.base + i as usize))
        .and_then(kf8::first_flow_end)
    {
        raw.truncate(end);
    }
    let index_at = |i: Option<u32>| {
        let i = i.ok_or_else(|| corrupt("AZW3 缺少正文结构索引"))?;
        indx::read(pdb, s.base + i as usize)
    };
    let skels = kf8::skeletons(&index_at(h.skel_index)?);
    let frags = kf8::fragments(&index_at(h.frag_index)?);
    let html = kf8::assemble(&raw, &skels, &frags)?;
    let ncx = read_ncx(pdb, s, Some(&frags), builder);
    Ok((html, ncx))
}

/// 读目录。KF8 的位置用 tag 6（片段号 + 偏移），MOBI6 用 tag 1（字节位置）。索引坏了只给警告。
fn read_ncx(
    pdb: &Pdb<'_>,
    s: &Section,
    frags: Option<&[kf8::Fragment]>,
    builder: &mut BookBuilder,
) -> Vec<NcxEntry> {
    let Some(i) = s.header.ncx_index else {
        return Vec::new();
    };
    let index = match indx::read(pdb, s.base + i as usize) {
        Ok(index) => index,
        Err(_) => {
            builder.warn("书里的目录损坏，已按标题分章，请在预览里检查");
            return Vec::new();
        }
    };
    let utf8 = s.header.is_utf8();
    // 先按原始序号读，再丢掉没有标题或位置无效的；父项（tag 21）是原始序号，要换算成过滤后的下标。
    let raw: Vec<Option<NcxEntry>> = index
        .entries
        .iter()
        .map(|e| {
            let pos = match (e.pair(6), frags) {
                (Some((fid, off)), Some(frags)) => {
                    frags.get(fid as usize)?.insert.checked_add(off as usize)?
                }
                _ => e.first(1)? as usize,
            };
            let title = e
                .first(3)
                .and_then(|k| index.cncx.get(&k))
                .map(|b| decode(b, utf8).trim().to_string())
                .filter(|t| !t.is_empty())?;
            Some(NcxEntry {
                title,
                depth: e.first(4).unwrap_or(0),
                parent: e.first(21).map(|p| p as usize),
                pos,
            })
        })
        .collect();
    remap_parents(raw)
}

/// 过滤掉空项，并把父项从原始序号换算成新下标。换算不出（父项被丢掉、越界、不在前面）的记为无父项。
fn remap_parents(raw: Vec<Option<NcxEntry>>) -> Vec<NcxEntry> {
    let mut new_index: Vec<Option<usize>> = vec![None; raw.len()];
    let mut out: Vec<NcxEntry> = Vec::new();
    for (n, entry) in raw.into_iter().enumerate() {
        let Some(mut e) = entry else { continue };
        e.parent = e
            .parent
            .filter(|&p| p < n)
            .and_then(|p| new_index[p])
            .filter(|&p| p < out.len());
        new_index[n] = Some(out.len());
        out.push(e);
    }
    out
}

/// 父子关系：有 tag 21 且有效时用它，否则按深度推。父项一定在前面（不会成环），
/// 层数不超过 `MAX_TOC_DEPTH`，更深的挂到最深允许层的祖先下。建树不递归。
fn toc_tree(entries: &[NcxEntry]) -> Vec<TocEntry> {
    // stack[k] = 当前路径上第 k 层的条目下标。
    let mut stack: Vec<usize> = Vec::new();
    let mut parents: Vec<Option<usize>> = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        if let Some(p) = e.parent {
            // 换到父项所在的路径上（祖先链最多 MAX_TOC_DEPTH 层）。
            stack.clear();
            let mut at = Some(p);
            while let Some(a) = at {
                stack.push(a);
                at = parents[a];
            }
            stack.reverse();
        }
        let level = (e.depth as usize)
            .min(stack.len())
            .max(if e.parent.is_some() { stack.len() } else { 0 })
            .min(MAX_TOC_DEPTH - 1);
        stack.truncate(level);
        parents.push(stack.last().copied());
        stack.push(i);
    }
    // 自底向上组装：子项下标总比父项大，倒序处理即可把每个节点挂到父项上。
    let mut nodes: Vec<Option<TocEntry>> = entries
        .iter()
        .map(|e| {
            Some(TocEntry {
                title: e.title.clone(),
                href: Some(format!("#{}", anchor_id(e.pos))),
                children: Vec::new(),
            })
        })
        .collect();
    let mut roots = Vec::new();
    for i in (0..entries.len()).rev() {
        let Some(mut node) = nodes[i].take() else {
            continue;
        };
        node.children.reverse();
        match parents[i] {
            Some(p) => {
                if let Some(parent) = nodes[p].as_mut() {
                    parent.children.push(node);
                }
            }
            None => roots.push(node),
        }
    }
    roots.reverse();
    roots
}

fn anchor_id(pos: usize) -> String {
    format!("aw-pos-{pos}")
}

/// MOBI6 的 `<guide><reference type="…" filepos=…>`：位置 → 结构语义。
fn guide_positions(html: &[u8]) -> Vec<(usize, ChapterKind)> {
    static REF: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)<reference\b[^>]*?\btype\s*=\s*"?([\w-]+)"?[^>]*?\bfilepos\s*=\s*"?0*(\d+)"#,
        )
        .ok()
    });
    let Some(re) = REF.as_ref() else {
        return Vec::new();
    };
    let head_end = html.len().min(64 * 1024);
    re.captures_iter(&html[..head_end])
        .filter_map(|c| {
            let kind = kind_of(std::str::from_utf8(c.get(1)?.as_bytes()).ok()?)?;
            let pos = std::str::from_utf8(c.get(2)?.as_bytes())
                .ok()?
                .parse()
                .ok()?;
            Some((pos, kind))
        })
        .filter(|(pos, _)| *pos > 0)
        .collect()
}

/// 在每个位置插入 `<a id="aw-pos-N"></a>`。位置落在标签里时移到 `<` 前；不切断 UTF-8 字符。
/// 位置已排好序，单遍扫描记住最近的 `<` / `>`，不对每个位置往回找。
fn insert_anchors(html: &[u8], positions: &BTreeSet<usize>) -> Vec<u8> {
    let mut points: Vec<(usize, usize)> = Vec::with_capacity(positions.len());
    let mut scanned = 0usize;
    let mut boundary: Option<usize> = None;
    for &p in positions {
        let pos = p.min(html.len());
        while scanned < pos {
            if matches!(html[scanned], b'<' | b'>') {
                boundary = Some(scanned);
            }
            scanned += 1;
        }
        points.push((safe_point(html, pos, boundary), p));
    }
    points.sort();
    let mut out = Vec::with_capacity(html.len() + points.len() * 24);
    let mut last = 0;
    for (at, pos) in points {
        out.extend_from_slice(&html[last..at]);
        out.extend_from_slice(format!(r#"<a id="{}"></a>"#, anchor_id(pos)).as_bytes());
        last = at;
    }
    out.extend_from_slice(&html[last..]);
    out
}

/// `boundary` 是 `pos` 之前最近的 `<` 或 `>`：是 `<` 说明位置在标签里，移到它前面；
/// 否则往后挪到下一个字符开头。
fn safe_point(html: &[u8], pos: usize, boundary: Option<usize>) -> usize {
    match boundary {
        Some(i) if html[i] == b'<' => i,
        _ => {
            let mut p = pos;
            while p < html.len() && html[p] & 0xC0 == 0x80 {
                p += 1;
            }
            p
        }
    }
}

/// 有目录：走 EPUB 同一套收集与建章。返回检测语言用的正文样本。
fn build_from_toc(
    html: &str,
    toc: &[TocEntry],
    landmarks: &[(Location, ChapterKind)],
    builder: &mut BookBuilder,
    read_image: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> String {
    let plan = flatten(toc);
    let mut collector = Collector::new(&plan, DOC);
    collector.start_file(DOC);
    let parsed = xhtml::parse(html, &collector.anchors_in(DOC));
    if let Some(err) = parsed.error {
        builder.warn(format!("正文 HTML 格式有误，可能缺少部分内容：{err}"));
    }
    for block in parsed.blocks {
        collector.push(DOC, block);
    }
    collector.apply_landmarks(&plan, DOC, landmarks);
    let (collected, preface) = collector.finish();
    let sample = sample_text(collected.iter().flat_map(|c| &c.paragraphs));
    emit(builder, &plan, collected, preface, read_image);
    sample
}

/// 没有目录：按出现过的最高一级标题（h1–h3）切章；一个标题都没有就按字数切。
fn split_by_headings(html: &str, builder: &mut BookBuilder) -> String {
    let parsed = xhtml::parse(html, &Default::default());
    let level = parsed
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading(l) if *l <= 3 => Some(*l),
            _ => None,
        })
        .min();
    let mut items = Vec::new();
    let mut pending = false;
    for block in parsed.blocks {
        match block {
            Block::Heading(l) => pending = Some(l) == level,
            Block::Para(p) if pending => {
                pending = false;
                items.push(Item::Heading(Level::Chapter, p));
            }
            Block::Para(p) => items.push(Item::Para(p)),
            _ => {}
        }
    }
    let sample = sample_text(items.iter().filter_map(|i| match i {
        Item::Para(p) => Some(p),
        Item::Heading(..) => None,
    }));
    if level.is_some() {
        builder.warn("书里没有目录，已按标题分章，请在预览里检查");
        build_tree(builder, items);
    } else {
        build_chunks(builder, items);
    }
    sample
}

fn sample_text<'a>(paras: impl Iterator<Item = &'a String>) -> String {
    let mut s = String::new();
    for p in paras {
        if s.chars().count() >= DETECT_SAMPLE_CHARS {
            break;
        }
        s.push_str(p);
    }
    s
}

/// 纯 PalmDOC 文本：每行一段。
fn plain_to_html(raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut out = String::from("<html><body>");
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let escaped = line
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        out.push_str(&format!("<p>{escaped}</p>"));
    }
    out.push_str("</body></html>");
    out.into_bytes()
}

/// 图片引用 → 图片记录：MOBI6 `recindex="00001"`（从 1 起），KF8 `kindle:embed:0001`（base32，从 1 起）。
fn image(pdb: &Pdb<'_>, h0: &Header, src: &str) -> Option<Vec<u8>> {
    let n = match src.find("kindle:embed:") {
        Some(i) => usize::from_str_radix(src.get(i + 13..i + 17)?, 32).ok()?,
        None => src.trim().parse::<usize>().ok()?,
    };
    let first = h0.first_image? as usize;
    pdb.record(first.checked_add(n.checked_sub(1)?)?)
        .map(<[u8]>::to_vec)
}

fn cover(pdb: &Pdb<'_>, h0: &Header) -> Option<Vec<u8>> {
    let first = h0.first_image? as usize;
    let off = h0.exth.cover_offset? as usize;
    pdb.record(first.checked_add(off)?).map(<[u8]>::to_vec)
}

fn format_of(path: &Path) -> SourceFormat {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    if ext.as_deref() == Some("azw3") {
        SourceFormat::Azw3
    } else {
        SourceFormat::Mobi
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_anchors_in_text_without_tags_are_fast() {
        // 没有标签的大段文字配上大量目录位置：每个位置都往回找标签边界会是 O(n·m)。
        let html = "文".repeat(200_000).into_bytes();
        let positions: BTreeSet<usize> = (0..20_000).map(|i| i * 30 + 1).collect();
        let started = std::time::Instant::now();
        let out = insert_anchors(&html, &positions);
        assert!(
            started.elapsed().as_millis() < 1500,
            "{:?}",
            started.elapsed()
        );
        assert!(String::from_utf8(out).is_ok());
    }

    #[test]
    fn anchors_move_out_of_tags_and_utf8() {
        let html = "<p id=\"x\">中文</p>".as_bytes();
        let set = |v: &[usize]| v.iter().copied().collect::<BTreeSet<_>>();
        // 位置 3 在 <p 标签里 → 移到 0；位置 11 在“中”的第 2 个字节 → 移到下一个字符开头
        let out = String::from_utf8(insert_anchors(html, &set(&[3, 11]))).expect("UTF-8");
        assert_eq!(
            out,
            "<a id=\"aw-pos-3\"></a><p id=\"x\">中<a id=\"aw-pos-11\"></a>文</p>"
        );
    }

    #[test]
    fn guide_reference() {
        let html = br#"<html><head><guide><reference type="text" title="x" filepos=0000000123 /><reference type="toc" filepos="0000000045"/></guide></head>"#;
        assert_eq!(
            guide_positions(html),
            [(123, ChapterKind::Body), (45, ChapterKind::Front)]
        );
    }

    /// 本机可选：真实 MOBI 的 MOBI6 与 KF8 两部分都读一遍。
    #[test]
    #[ignore = "需要设置 AW_SAMPLE_MOBI"]
    fn local_sample_both_sections() {
        let Ok(path) = std::env::var("AW_SAMPLE_MOBI") else {
            return;
        };
        let data = std::fs::read(&path).expect("读样本");
        let mut firsts = Vec::new();
        for mode in [Mode::Mobi6Only, Mode::Auto] {
            let t = std::time::Instant::now();
            let book = read_bytes(Path::new(&path), &data, mode).expect("导入");
            let ch: Vec<_> = book.preview.chapters().collect();
            eprintln!(
                "{mode:?}：{} 章，{:?}，前 6 章 {:?}，警告 {:?}",
                ch.len(),
                t.elapsed(),
                ch.iter()
                    .take(6)
                    .map(|c| (&c.title, c.chapter_kind, c.char_count))
                    .collect::<Vec<_>>(),
                book.preview.warnings.iter().take(3).collect::<Vec<_>>()
            );
            assert!(ch.len() > 10, "{mode:?}");
            let body = ch
                .iter()
                .find(|c| c.chapter_kind == ChapterKind::Body)
                .expect("正文章");
            let paras = book.chapter_paragraphs(body).to_vec();
            eprintln!(
                "{mode:?} 第一个正文章开头：{:?}",
                paras.iter().take(2).collect::<Vec<_>>()
            );
            firsts.push(paras);
        }
        assert_eq!(firsts[0], firsts[1], "MOBI6 与 KF8 读出的正文应一致");
    }
}
