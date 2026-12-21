// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 目录：EPUB 3 `nav.xhtml` 的 `<nav epub:type="toc">`，EPUB 2 `toc.ncx`。

use quick_xml::events::Event;

use super::xml::{attr, collapse_ws, end_local_name, local_name, reader, resolve_ref};

/// 目录树最多这么多层；更深的目录项挂到第 `MAX_TOC_DEPTH` 层的祖先下（和兄弟并列）。
/// 防止构造的深层目录在递归（建树、拍平、释放）时把后台线程栈打爆。
pub(crate) const MAX_TOC_DEPTH: usize = 8;

/// 目录项。`href` 是目录文件里的原始写法（相对目录文件）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TocEntry {
    pub title: String,
    pub href: Option<String>,
    pub children: Vec<TocEntry>,
}

impl TocEntry {
    /// 子树深度：叶子为 1。
    pub fn depth(&self) -> usize {
        1 + self.children.iter().map(TocEntry::depth).max().unwrap_or(0)
    }
}

/// 把栈顶目录项挂到父项或根列表上。超过 `MAX_TOC_DEPTH` 层的挂到最深允许层的祖先下，
/// 这样栈里第 `MAX_TOC_DEPTH` 层及以下的项永远没有子项，树深不超过 `MAX_TOC_DEPTH + 1`。
fn pop_into(stack: &mut Vec<TocEntry>, roots: &mut Vec<TocEntry>) {
    if let Some(mut done) = stack.pop() {
        done.title = collapse_ws(&done.title);
        let parent = stack.len().min(MAX_TOC_DEPTH).checked_sub(1);
        match parent.and_then(|i| stack.get_mut(i)) {
            Some(parent) => parent.children.push(done),
            None => roots.push(done),
        }
    }
}

/// 解析 nav.xhtml 里的 toc 目录。
pub fn parse_nav(src: &str) -> Vec<TocEntry> {
    let mut r = reader(src);
    let mut roots = Vec::new();
    let mut stack: Vec<TocEntry> = Vec::new();
    let mut nav_depth = 0usize;
    let mut label = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(&e);
                if nav_depth == 0 {
                    let is_toc = name == "nav"
                        && attr(&e, "type")
                            .is_some_and(|t| t.split_whitespace().any(|x| x == "toc"));
                    if is_toc {
                        nav_depth = 1;
                    }
                    continue;
                }
                nav_depth += 1;
                match name.as_str() {
                    "li" => stack.push(TocEntry::default()),
                    "a" | "span" if !stack.is_empty() => {
                        label = true;
                        if let (Some(top), Some(h)) = (stack.last_mut(), attr(&e, "href")) {
                            top.href.get_or_insert(h);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) if nav_depth > 0 => {
                nav_depth -= 1;
                match end_local_name(e.name().as_ref()).as_str() {
                    "li" => pop_into(&mut stack, &mut roots),
                    "a" | "span" => label = false,
                    "nav" if nav_depth == 0 => break,
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if label => {
                if let Some(top) = stack.last_mut() {
                    top.title.push_str(&t.html_content());
                }
            }
            Ok(Event::GeneralRef(g)) if label => {
                if let Some(top) = stack.last_mut() {
                    top.title.push_str(&resolve_ref(&g));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    while !stack.is_empty() {
        pop_into(&mut stack, &mut roots);
    }
    roots
}

/// 解析 toc.ncx 的 navMap。
pub fn parse_ncx(src: &str) -> Vec<TocEntry> {
    let mut r = reader(src);
    let mut roots = Vec::new();
    let mut stack: Vec<TocEntry> = Vec::new();
    let mut label = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => match local_name(&e).as_str() {
                "navpoint" => stack.push(TocEntry::default()),
                "navlabel" => label = true,
                "content" => set_src(&mut stack, &e),
                _ => {}
            },
            Ok(Event::Empty(e)) if local_name(&e) == "content" => set_src(&mut stack, &e),
            Ok(Event::End(e)) => match end_local_name(e.name().as_ref()).as_str() {
                "navpoint" => pop_into(&mut stack, &mut roots),
                "navlabel" => label = false,
                _ => {}
            },
            Ok(Event::Text(t)) if label => {
                if let Some(top) = stack.last_mut() {
                    top.title.push_str(&t.html_content());
                }
            }
            Ok(Event::GeneralRef(g)) if label => {
                if let Some(top) = stack.last_mut() {
                    top.title.push_str(&resolve_ref(&g));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    while !stack.is_empty() {
        pop_into(&mut stack, &mut roots);
    }
    roots
}

fn set_src(stack: &mut [TocEntry], e: &quick_xml::events::BytesStart<'_>) {
    if let (Some(top), Some(src)) = (stack.last_mut(), attr(e, "src")) {
        top.href.get_or_insert(src);
    }
}

/// 解析 nav.xhtml 里的 `<nav epub:type="landmarks">`：(epub:type, href 原始写法)。
pub fn parse_landmarks(src: &str) -> Vec<(String, String)> {
    let mut r = reader(src);
    let mut out = Vec::new();
    let mut depth = 0usize;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(&e);
                if depth > 0 {
                    depth += 1;
                } else if name == "nav"
                    && attr(&e, "type")
                        .is_some_and(|t| t.split_whitespace().any(|x| x == "landmarks"))
                {
                    depth = 1;
                    continue;
                }
                if depth > 0
                    && name == "a"
                    && let (Some(kind), Some(href)) = (attr(&e, "type"), attr(&e, "href"))
                {
                    out.push((kind, href));
                }
            }
            Ok(Event::End(_)) if depth > 0 => depth -= 1,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}
