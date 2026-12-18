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

/// 一个文件里出错超过这么多次就放弃剩下的部分（文件基本不是 XHTML 了）。
const MAX_ERRORS: usize = 64;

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
///
/// quick-xml 碰到语法错误后会停在原地（之后只返回 Eof），所以出错时记下第一条错误，
/// 从出错位置之后的下一个 `<` 重新开始读，不让一处不规范的写法吞掉后面整章正文。
pub fn parse(src: &str, targets: &HashSet<String>) -> Parsed {
    let mut st = State {
        targets,
        out: Parsed::default(),
        text: String::new(),
        skip: 0,
        in_heading: false,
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
    fn dangling_amp_kept() {
        let (p, err) = paras("<p>AT&T 和 R&D。</p><p>二。</p>");
        assert_eq!(p, vec!["AT&T 和 R&D。", "二。"]);
        assert!(err.is_none());
    }
}
