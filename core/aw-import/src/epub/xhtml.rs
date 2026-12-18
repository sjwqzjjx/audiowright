// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! XHTML → 段落：块级元素是段落边界；丢掉 script、style、rt；记下锚点和图片。

use std::collections::HashSet;

use quick_xml::events::{BytesStart, Event};

use super::xml::{attr, collapse_ws, end_local_name, local_name, reader, resolve_ref};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// 目录指向的锚点（只报告 `targets` 里的 id）。
    Anchor(String),
    Para(String),
    /// 图片的 src 原始写法（相对这个 XHTML 文件）。
    Image(String),
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub blocks: Vec<Block>,
    /// 第一个 h1–h3 的文字（没有目录时当章标题）。
    pub first_heading: Option<String>,
    /// 解析出错时的说明（已解析的部分仍然保留）。
    pub error: Option<String>,
}

const SKIP: &[&str] = &["script", "style", "rt", "rp", "head", "noscript"];
const BLOCK: &[&str] = &[
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "br",
    "section",
    "article",
    "header",
    "footer",
    "aside",
    "figure",
    "figcaption",
    "tr",
    "td",
    "th",
    "dt",
    "dd",
    "pre",
    "hr",
    "table",
    "ul",
    "ol",
    "body",
];

struct State<'t> {
    targets: &'t HashSet<String>,
    out: Parsed,
    text: String,
    skip: usize,
    in_heading: bool,
}

impl State<'_> {
    fn flush(&mut self) {
        let para = collapse_ws(&self.text);
        self.text.clear();
        if para.is_empty() {
            return;
        }
        if self.in_heading && self.out.first_heading.is_none() {
            self.out.first_heading = Some(para.clone());
        }
        self.out.blocks.push(Block::Para(para));
    }

    fn start(&mut self, e: &BytesStart<'_>, empty: bool) {
        let name = local_name(e);
        if self.skip > 0 {
            self.skip += usize::from(!empty);
            return;
        }
        if SKIP.contains(&name.as_str()) {
            self.skip = usize::from(!empty);
            return;
        }
        let id = attr(e, "id").or_else(|| (name == "a").then(|| attr(e, "name")).flatten());
        let targeted = id.filter(|id| self.targets.contains(id));
        if BLOCK.contains(&name.as_str()) || targeted.is_some() {
            self.flush();
        }
        if let Some(id) = targeted {
            self.out.blocks.push(Block::Anchor(id));
        }
        if matches!(name.as_str(), "h1" | "h2" | "h3") {
            self.in_heading = true;
        }
        if matches!(name.as_str(), "img" | "image") {
            let src = attr(e, "src").or_else(|| attr(e, "href"));
            if let Some(src) = src {
                self.out.blocks.push(Block::Image(src));
            }
        }
    }

    fn end(&mut self, name: &str) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if BLOCK.contains(&name) {
            self.flush();
        }
        if matches!(name, "h1" | "h2" | "h3") {
            self.in_heading = false;
        }
    }

    fn text(&mut self, s: &str) {
        if self.skip == 0 {
            self.text.push_str(s);
        }
    }
}

/// 解析一个 XHTML 文件。`targets` 是目录指向这个文件的锚点 id。
pub fn parse(src: &str, targets: &HashSet<String>) -> Parsed {
    let mut st = State {
        targets,
        out: Parsed::default(),
        text: String::new(),
        skip: 0,
        in_heading: false,
    };
    let mut r = reader(src);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => st.start(&e, false),
            Ok(Event::Empty(e)) => {
                st.start(&e, true);
                let name = local_name(&e);
                if st.skip == 0 && BLOCK.contains(&name.as_str()) {
                    st.flush();
                }
            }
            Ok(Event::End(e)) => st.end(&end_local_name(e.name().as_ref())),
            Ok(Event::Text(t)) => st.text(&t.html_content()),
            Ok(Event::CData(t)) => st.text(&t.html_content()),
            Ok(Event::GeneralRef(g)) => st.text(&resolve_ref(&g)),
            Ok(Event::Eof) => break,
            Err(e) => {
                st.out.error = Some(e.to_string());
                break;
            }
            _ => {}
        }
    }
    st.flush();
    st.out
}
