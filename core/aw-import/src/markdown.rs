// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! Markdown 导入（设计 §10.1）：pulldown-cmark 解析成“标题 / 段落”序列，再按 TXT 的规则建卷章。
//!
//! - front matter（`---` YAML 块或 `+++` TOML 块）取书名、作者后丢弃；
//! - 丢掉图片、链接地址（含 `<https://…>` 自动链接）、代码块、HTML 标签与注释（块级 HTML 里的文字保留）；表格每行一段，只留单元格文字；
//! - 层级：至少两个 `#` → `#` 为章（全是“第X卷 / Part N”且 `##` ≥ 2 时 `#` 为卷、`##` 为章）；
//!   只有一个 `#` 且 `##` ≥ 2 → `##` 为章，`#` 和 front matter 的书名相同时只当书名，否则建卷
//!   （没有 front matter 时它同时作书名）；没有 `#` → 出现过的最高一级为章。
//!   更低级的标题作为普通段落保留。

use std::path::Path;

use aw_text::{Lang, detect_lang};
use std::collections::HashSet;

use pulldown_cmark::{Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

use crate::build::{BookBuilder, BookMeta};
use crate::encoding::decode;
use crate::epub::xhtml;
use crate::epub::xml::collapse_ws;
use crate::headings::{Level, is_volume_heading};
use crate::txt::{Item, build_chunks, build_tree};
use crate::{ImportError, ImportedBook, SourceFormat};

/// 检测全书语言时取开头多少个字符。
const DETECT_SAMPLE_CHARS: usize = 4000;

/// 解析出来的一块：标题（级别 1–6）或段落。
enum Block {
    Heading(u8, String),
    Para(String),
}

#[derive(Default)]
struct FrontMatter {
    title: Option<String>,
    author: Option<String>,
}

pub(crate) fn read(path: &Path) -> Result<ImportedBook, ImportError> {
    let bytes = std::fs::read(path)?;
    let decoded = decode(&bytes);
    let text = decoded.text.replace("\r\n", "\n").replace('\r', "\n");
    let (blocks, front) = parse(&text);
    let sample: String = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p.as_str()),
            Block::Heading(..) => None,
        })
        .flat_map(str::chars)
        .take(DETECT_SAMPLE_CHARS)
        .collect();
    let language = detect_lang(&sample, Lang::Zh);
    let (items, h1_title) = to_items(blocks, front.title.as_deref());
    let mut builder = BookBuilder::default();
    if let Some(w) = decoded.warning {
        builder.warn(w);
    }
    if items.iter().any(|i| matches!(i, Item::Heading(..))) {
        build_tree(&mut builder, items);
    } else {
        build_chunks(&mut builder, items);
    }
    let title = front.title.or(h1_title).unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    Ok(builder.finish(BookMeta {
        source_path: path.to_path_buf(),
        format: SourceFormat::Markdown,
        title,
        author: front.author,
        language,
        cover: None,
    }))
}

/// 解析状态：当前段落的文字、被跳过的嵌套深度（图片、代码块）、front matter。
#[derive(Default)]
struct State {
    blocks: Vec<Block>,
    text: String,
    skip: usize,
    heading: Option<u8>,
    in_meta: bool,
    meta: String,
    /// 正在收集的块级 HTML。
    html: Option<String>,
    /// 每个打开的链接是否是自动链接（自动链接的文字就是地址，不读）。
    links: Vec<bool>,
}

impl State {
    fn flush(&mut self) {
        let para = collapse_ws(&self.text);
        self.text.clear();
        if para.is_empty() {
            return;
        }
        let block = match self.heading {
            Some(level) => Block::Heading(level, para),
            None => Block::Para(para),
        };
        self.blocks.push(block);
    }

    fn start(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Image { .. } | Tag::CodeBlock(_) | Tag::FootnoteDefinition(_) => self.skip += 1,
            Tag::MetadataBlock(_) => self.in_meta = true,
            Tag::HtmlBlock => {
                self.flush();
                self.html = Some(String::new());
            }
            Tag::Link { link_type, .. } => {
                let auto = matches!(link_type, LinkType::Autolink | LinkType::Email);
                self.skip += usize::from(auto);
                self.links.push(auto);
            }
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(heading_number(*level));
            }
            Tag::Paragraph | Tag::Item | Tag::BlockQuote(_) | Tag::TableHead | Tag::TableRow => {
                self.flush();
            }
            Tag::TableCell => self.separate(),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Image | TagEnd::CodeBlock | TagEnd::FootnoteDefinition => {
                self.skip = self.skip.saturating_sub(1);
            }
            TagEnd::MetadataBlock(_) => self.in_meta = false,
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    self.html_blocks(&html);
                }
            }
            TagEnd::Link => {
                let auto = self.links.pop() == Some(true);
                self.skip = self.skip.saturating_sub(usize::from(auto));
            }
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = None;
            }
            TagEnd::Paragraph
            | TagEnd::Item
            | TagEnd::BlockQuote(_)
            | TagEnd::TableHead
            | TagEnd::TableRow => self.flush(),
            _ => {}
        }
    }

    /// 块级 HTML：去掉注释、脚本和样式，保留其中的文字；h1–h6 仍作标题。
    fn html_blocks(&mut self, html: &str) {
        let parsed = xhtml::parse(&format!("<div>{html}</div>"), &HashSet::new());
        let mut level = None;
        for block in parsed.blocks {
            match block {
                xhtml::Block::Heading(l) => level = Some(l),
                xhtml::Block::Para(p) => {
                    self.blocks.push(match level.take() {
                        Some(l) => Block::Heading(l, p),
                        None => Block::Para(p),
                    });
                }
                _ => {}
            }
        }
    }

    fn html_text(&mut self, s: &str) {
        // 行内 HTML（标签、注释）不朗读；标签之间的文字会作为普通文字事件出现
        if let Some(buf) = self.html.as_mut() {
            buf.push_str(s);
        }
    }

    /// 单元格之间留一个空格。
    fn separate(&mut self) {
        if !self.text.trim().is_empty() {
            self.text.push(' ');
        }
    }

    fn text(&mut self, s: &str) {
        if self.in_meta {
            self.meta.push_str(s);
        } else if self.skip == 0 {
            self.text.push_str(s);
        }
    }
}

fn heading_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn parse(text: &str) -> (Vec<Block>, FrontMatter) {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES;
    let mut st = State::default();
    for event in Parser::new_ext(text, opts) {
        match event {
            Event::Start(tag) => st.start(&tag),
            Event::End(tag) => st.end(tag),
            Event::Text(t) | Event::Code(t) => st.text(&t),
            // 软换行交给 collapse_ws：中文之间去掉，其余变空格
            Event::SoftBreak | Event::HardBreak => st.text("\n"),
            Event::Html(t) | Event::InlineHtml(t) => st.html_text(&t),
            // 脚注引用、分隔线等都不朗读
            _ => {}
        }
    }
    st.flush();
    let front = front_matter(&st.meta);
    (st.blocks, front)
}

/// 只认简单的 `key: value`（值可带引号、可以是 `[a, b]` 列表，取第一项）。
fn front_matter(src: &str) -> FrontMatter {
    let mut fm = FrontMatter::default();
    for line in src.lines() {
        // YAML 用 `key: value`，TOML 用 `key = value`
        let Some((key, value)) = line.split_once([':', '=']) else {
            continue;
        };
        let value = clean_value(value);
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "title" => fm.title = fm.title.or(Some(value)),
            "author" | "authors" | "creator" => fm.author = fm.author.or(Some(value)),
            _ => {}
        }
    }
    fm
}

fn clean_value(raw: &str) -> String {
    let v = raw.trim();
    let v = v
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .map_or(v, |inner| inner.split(',').next().unwrap_or(""));
    v.trim().trim_matches(['"', '\'']).trim().to_string()
}

/// 标题分级（见模块说明）。
struct Levels {
    volume: Option<u8>,
    chapter: Option<u8>,
    /// 全书唯一的 `#`（下面有多个 `##`）：它的文字可作书名。
    single_h1: bool,
}

fn decide_levels(blocks: &[Block]) -> Levels {
    let titles = |level: u8| {
        blocks.iter().filter_map(move |b| match b {
            Block::Heading(l, t) if *l == level => Some(t.as_str()),
            _ => None,
        })
    };
    let h1 = titles(1).count();
    let h2 = titles(2).count();
    let none = Levels {
        volume: None,
        chapter: None,
        single_h1: false,
    };
    match h1 {
        0 => Levels {
            chapter: blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Heading(l, _) => Some(*l),
                    Block::Para(_) => None,
                })
                .min(),
            ..none
        },
        1 if h2 >= 2 => Levels {
            volume: Some(1),
            chapter: Some(2),
            single_h1: true,
        },
        1 => Levels {
            chapter: Some(1),
            ..none
        },
        _ if h2 >= 2 && titles(1).all(is_volume_heading) => Levels {
            volume: Some(1),
            chapter: Some(2),
            ..none
        },
        _ => Levels {
            chapter: Some(1),
            ..none
        },
    }
}

/// 标题 / 段落 → TXT 的建树输入。返回条目和唯一的 `#` 的文字（可作书名）。
fn to_items(blocks: Vec<Block>, front_title: Option<&str>) -> (Vec<Item>, Option<String>) {
    let levels = decide_levels(&blocks);
    let mut title = None;
    let same = |t: &str| front_title.is_some_and(|f| crate::epub::assemble::same_title(f, t));
    let items = blocks
        .into_iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(Item::Para(p)),
            Block::Heading(1, t) if levels.single_h1 && same(&t) => None,
            Block::Heading(1, t) if levels.single_h1 => {
                title = Some(t.clone());
                Some(Item::Heading(Level::Volume, t))
            }
            Block::Heading(l, t) if Some(l) == levels.volume => {
                Some(Item::Heading(Level::Volume, t))
            }
            Block::Heading(l, t) if Some(l) == levels.chapter => {
                Some(Item::Heading(Level::Chapter, t))
            }
            Block::Heading(_, t) => Some(Item::Para(t)),
        })
        .collect();
    (items, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_values() {
        let fm = front_matter("title: \"山海旧事\"\nauthors: [林知远, 某人]\nother: x");
        assert_eq!(fm.title.as_deref(), Some("山海旧事"));
        assert_eq!(fm.author.as_deref(), Some("林知远"));
    }
}
