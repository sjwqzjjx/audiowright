// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! XHTML → 段落：块级元素是段落边界；丢掉 script、style、rt；记下锚点和图片。

use std::collections::HashSet;

use quick_xml::events::{BytesStart, Event};

use super::semantic::{is_in_chapter, kind_of};
use super::xml::{attr, collapse_ws, end_local_name, local_name, reader, resolve_ref};
use crate::ChapterKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// 目录指向的锚点（只报告 `targets` 里的 id）。
    Anchor(String),
    Para(String),
    /// 图片的 src 原始写法（相对这个 XHTML 文件）。
    Image(String),
    /// 块级元素上的 `epub:type` 结构语义（cover、copyright-page、bodymatter…）。
    Semantic(ChapterKind),
    /// h1–h6 开始（后面紧跟的段落就是标题文字）。没有目录时按它切章。
    Heading(u8),
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub blocks: Vec<Block>,
    /// 第一个 h1–h3 的文字（没有目录时当章标题）。
    pub first_heading: Option<String>,
    /// 解析出错时的说明（已解析的部分仍然保留）。
    pub error: Option<String>,
}

/// 一个文件里出错超过这么多次就放弃剩下的部分（文件基本不是 XHTML 了）。
const MAX_ERRORS: usize = 64;

const SKIP: &[&str] = &["script", "style", "rt", "rp", "head", "noscript"];
/// HTML 的空元素：不规范的写法里没有结束标签，不能计入跳过深度。
const VOID: &[&str] = &[
    "meta", "link", "br", "img", "hr", "input", "base", "col", "embed", "source", "wbr", "area",
    "param", "track", "image",
];
/// 这些元素上的 `epub:type` 才算章的结构语义（行内的 noteref 等不算）。
const SEMANTIC_HOST: &[&str] = &[
    "body", "section", "div", "nav", "article", "aside", "header", "footer", "main",
];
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
    /// 正在跳过的最外层元素名：它结束时直接清零（里面不规范的未闭合标签不影响）。
    skip_root: String,
    in_heading: bool,
    /// 已经出现过“正文”语义（chapter、bodymatter 等）。之后章内的引文（epigraph）不再报告。
    body_semantic: bool,
    /// 最近一个还没结束的标题标记在 `out.blocks` 里的位置。
    heading_at: Option<usize>,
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
        let opens = !empty && !VOID.contains(&name.as_str());
        if self.skip > 0 {
            self.skip += usize::from(opens);
            return;
        }
        if SKIP.contains(&name.as_str()) {
            self.skip = usize::from(opens);
            self.skip_root = name;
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
        if SEMANTIC_HOST.contains(&name.as_str())
            && let Some(types) = attr(e, "type")
            && let Some(kind) = kind_of(&types)
            && !(self.body_semantic && is_in_chapter(&types))
        {
            self.body_semantic |= kind == ChapterKind::Body;
            self.out.blocks.push(Block::Semantic(kind));
        }
        if let Some(level) = heading_level(&name) {
            self.heading_at = Some(self.out.blocks.len());
            self.out.blocks.push(Block::Heading(level));
        }
        if matches!(name.as_str(), "h1" | "h2" | "h3") {
            self.in_heading = true;
        }
        if matches!(name.as_str(), "img" | "image") {
            let src = attr(e, "src")
                .or_else(|| attr(e, "href"))
                .or_else(|| attr(e, "recindex"));
            if let Some(src) = src {
                self.out.blocks.push(Block::Image(src));
            }
        }
    }

    fn end(&mut self, name: &str) {
        if self.skip > 0 {
            if name == self.skip_root {
                self.skip = 0;
            } else if !VOID.contains(&name) {
                self.skip -= 1;
            }
            return;
        }
        if BLOCK.contains(&name) {
            self.flush();
        }
        if heading_level(name).is_some() {
            self.drop_empty_heading();
        }
        if matches!(name, "h1" | "h2" | "h3") {
            self.in_heading = false;
        }
    }

    /// 标题元素里没有文字（例如只放了一张图）：撤掉它的标题标记，免得下一段正文被当成标题。
    fn drop_empty_heading(&mut self) {
        let blocks = &mut self.out.blocks;
        if let Some(at) = self.heading_at.take()
            && !blocks[at..].iter().any(|b| matches!(b, Block::Para(_)))
        {
            blocks.remove(at);
        }
    }

    fn text(&mut self, s: &str) {
        if self.skip == 0 {
            self.text.push_str(s);
        }
    }
}

/// 解析一个 XHTML 文件。`targets` 是目录指向这个文件的锚点 id。
///
/// quick-xml 碰到语法错误后会停在原地（之后只返回 Eof），所以出错时记下第一条错误，
/// 从出错位置之后的下一个 `<` 重新开始读，不让一处不规范的写法吞掉后面整章正文。
pub fn parse(src: &str, targets: &HashSet<String>) -> Parsed {
    let mut st = State {
        targets,
        out: Parsed::default(),
        text: String::new(),
        skip: 0,
        skip_root: String::new(),
        in_heading: false,
        body_semantic: false,
        heading_at: None,
    };
    let mut offset = 0;
    let mut errors = 0;
    while let Some(err_at) = read_from(&mut st, src, offset) {
        errors += 1;
        let Some(next) = next_tag(src, err_at) else {
            break;
        };
        if errors > MAX_ERRORS {
            break;
        }
        offset = next;
    }
    st.flush();
    st.out
}

/// 从 `offset` 读到文件末尾。出错时记下错误，返回出错位置（相对整个 `src`）。
fn read_from(st: &mut State<'_>, src: &str, offset: usize) -> Option<usize> {
    let mut r = reader(&src[offset..]);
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
            Ok(Event::Eof) => return None,
            Err(e) => {
                st.out.error.get_or_insert_with(|| e.to_string());
                let pos = usize::try_from(r.error_position()).unwrap_or(0);
                return Some(offset + pos);
            }
            _ => {}
        }
    }
}

fn heading_level(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'h', d @ b'1'..=b'6'] => Some(d - b'0'),
        _ => None,
    }
}

/// `at` 之后（不含 `at`）的下一个 `<`。`<` 是 ASCII，返回的位置一定在字符边界上。
fn next_tag(src: &str, at: usize) -> Option<usize> {
    let start = at.checked_add(1)?;
    src.as_bytes()
        .get(start..)?
        .iter()
        .position(|&b| b == b'<')
        .map(|i| start + i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paras(body: &str) -> (Vec<String>, Option<String>) {
        let p = parse(
            &format!("<html><body>{body}</body></html>"),
            &HashSet::new(),
        );
        let paras = p
            .blocks
            .into_iter()
            .filter_map(|b| match b {
                Block::Para(s) => Some(s),
                _ => None,
            })
            .collect();
        (paras, p.error)
    }

    #[test]
    fn syntax_error_does_not_swallow_rest() {
        let (p, err) = paras("<p>一。</p><!x><p>二。</p><p>三。</p>");
        assert_eq!(p, vec!["一。", "二。", "三。"]);
        assert!(err.is_some());
    }

    #[test]
    fn unclosed_comment_does_not_swallow_rest() {
        let (p, _) = paras("<p>一。</p><!-- x <p>二。</p>");
        assert_eq!(p, vec!["一。", "二。"]);
    }

    #[test]
    fn unclosed_void_in_head_does_not_hide_body() {
        let p = parse(
            "<html><head><meta charset=utf-8><link rel=x></head><body><p>正文。</p></body></html>",
            &HashSet::new(),
        );
        assert!(p.blocks.contains(&Block::Para("正文。".into())));
    }

    #[test]
    fn semantic_and_heading_blocks() {
        let p = parse(
            r#"<html><body epub:type="frontmatter"><section epub:type="copyright-page"><h2>说明</h2><p>x</p><span epub:type="noteref">1</span></section></body></html>"#,
            &HashSet::new(),
        );
        let sem: Vec<_> = p
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Semantic(_)))
            .collect();
        assert_eq!(
            sem,
            [
                &Block::Semantic(ChapterKind::Front),
                &Block::Semantic(ChapterKind::Front)
            ]
        );
        assert!(p.blocks.contains(&Block::Heading(2)));
    }

    #[test]
    fn dangling_amp_kept() {
        let (p, err) = paras("<p>AT&T 和 R&D。</p><p>二。</p>");
        assert_eq!(p, vec!["AT&T 和 R&D。", "二。"]);
        assert!(err.is_none());
    }
}
