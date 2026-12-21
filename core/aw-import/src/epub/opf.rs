// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! container.xml 和 OPF：书名、作者、语言、封面、spine 顺序、目录文件。

use quick_xml::events::Event;

use super::path::resolve;
use super::xml::{attr, local_name, reader};

#[derive(Debug, Default)]
pub struct Package {
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    /// spine 里的文件（包内完整路径），按阅读顺序。
    pub spine: Vec<String>,
    pub nav_path: Option<String>,
    pub ncx_path: Option<String>,
    pub cover_path: Option<String>,
    /// EPUB 2 guide：(type, 位置)。
    pub guide: Vec<(String, super::path::Location)>,
}

/// container.xml 里第一个 rootfile 的路径。
pub fn rootfile(src: &str) -> Option<String> {
    let mut r = reader(src);
    loop {
        match r.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) if local_name(&e) == "rootfile" => {
                return attr(&e, "full-path");
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

struct Item {
    id: String,
    path: String,
    media_type: String,
    properties: String,
}

#[derive(Default)]
struct Raw {
    meta_text: Option<(String, String)>,
    title: Option<String>,
    author: Option<String>,
    language: Option<String>,
    cover_id: Option<String>,
    items: Vec<Item>,
    spine_ids: Vec<String>,
    toc_id: Option<String>,
    guide: Vec<(String, super::path::Location)>,
}

pub fn parse_opf(src: &str, opf_path: &str) -> Package {
    let raw = scan(src, opf_path);
    let find = |id: &str| raw.items.iter().find(|i| i.id == id);
    let spine = raw
        .spine_ids
        .iter()
        .filter_map(|id| find(id))
        .map(|i| i.path.clone())
        .collect();
    let has_prop = |i: &&Item, p: &str| i.properties.split_whitespace().any(|x| x == p);
    let nav_path = raw
        .items
        .iter()
        .find(|i| has_prop(i, "nav"))
        .map(|i| i.path.clone());
    let ncx_path = raw
        .toc_id
        .as_deref()
        .and_then(find)
        .or_else(|| {
            raw.items
                .iter()
                .find(|i| i.media_type == "application/x-dtbncx+xml")
        })
        .map(|i| i.path.clone());
    let cover_path = raw
        .items
        .iter()
        .find(|i| has_prop(i, "cover-image"))
        .or_else(|| raw.cover_id.as_deref().and_then(find))
        .filter(|i| i.media_type.starts_with("image/"))
        .map(|i| i.path.clone());
    Package {
        title: raw.title,
        author: raw.author,
        language: raw.language,
        spine,
        nav_path,
        ncx_path,
        cover_path,
        guide: raw.guide,
    }
}

fn scan(src: &str, opf_path: &str) -> Raw {
    let mut raw = Raw::default();
    let mut r = reader(src);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                let name = local_name(&e);
                element(&mut raw, &e, &name, opf_path);
                if matches!(name.as_str(), "title" | "creator" | "language") {
                    raw.meta_text = Some((name, String::new()));
                }
            }
            Ok(Event::Empty(e)) => {
                let name = local_name(&e);
                element(&mut raw, &e, &name, opf_path);
            }
            Ok(Event::Text(t)) => {
                if let Some((_, buf)) = raw.meta_text.as_mut() {
                    buf.push_str(&t.html_content());
                }
            }
            Ok(Event::GeneralRef(g)) => {
                if let Some((_, buf)) = raw.meta_text.as_mut() {
                    buf.push_str(&super::xml::resolve_ref(&g));
                }
            }
            Ok(Event::End(_)) => finish_meta(&mut raw),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    raw
}

fn finish_meta(raw: &mut Raw) {
    let Some((name, text)) = raw.meta_text.take() else {
        return;
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let slot = match name.as_str() {
        "title" => &mut raw.title,
        "creator" => &mut raw.author,
        _ => &mut raw.language,
    };
    if slot.is_none() {
        *slot = Some(text);
    }
}

fn element(raw: &mut Raw, e: &quick_xml::events::BytesStart<'_>, name: &str, opf_path: &str) {
    match name {
        "item" => {
            let (Some(id), Some(href)) = (attr(e, "id"), attr(e, "href")) else {
                return;
            };
            raw.items.push(Item {
                id,
                path: resolve(opf_path, &href).0,
                media_type: attr(e, "media-type").unwrap_or_default(),
                properties: attr(e, "properties").unwrap_or_default(),
            });
        }
        "itemref" => {
            if let Some(id) = attr(e, "idref") {
                raw.spine_ids.push(id);
            }
        }
        "spine" => raw.toc_id = attr(e, "toc"),
        "reference" => {
            if let (Some(kind), Some(href)) = (attr(e, "type"), attr(e, "href")) {
                raw.guide.push((kind, resolve(opf_path, &href)));
            }
        }
        "meta" if attr(e, "name").as_deref() == Some("cover") => raw.cover_id = attr(e, "content"),
        _ => {}
    }
}
