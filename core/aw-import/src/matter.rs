// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 前置 / 后置页识别（设计 §10.2）：所有格式共用，在 `BookBuilder::finish` 里对全书的章统一判断。
//!
//! 判据按优先级：结构语义（EPUB 的 epub:type、guide / landmarks）> 标题关键词 > 内容特征。
//! 关键词命中的章在正文第一章之前判前置、之后判后置。内容特征只在“前置区”（正文第一章之前）、
//! 该章之前的累计字数不超过全书 15%、且本章是短页时生效；标题像正文章节的永远不因内容特征被判前置。
//! 拿不准时留作正文，并标 `maybe_front`。

use std::sync::LazyLock;

use regex::Regex;

use crate::ChapterKind;
use crate::classify::{char_count, keyword_kind, keyword_kind_in_body};
use crate::headings::is_body_heading;

/// 短页：不含空白的字数不超过这么多。
const SHORT_PAGE_CHARS: u64 = 2000;
/// 内容特征只对全书开头这么大比例的字数内生效。
const FRONT_ZONE_RATIO: f64 = 0.15;
/// 有图且字数不超过这么多 → 封面。
const COVER_MAX_CHARS: u64 = 30;
/// 含书名 / 作者名、字数不超过这么多 → 可能是书名页。
const TITLE_PAGE_MAX_CHARS: u64 = 200;
/// 目录条目页：至少这么多条。
const TOC_MIN_LINES: usize = 3;
/// 目录条目占比（百分比）达到这个就判前置；达到 `TOC_HINT_PERCENT` 只提示。
const TOC_FRONT_PERCENT: usize = 60;
const TOC_HINT_PERCENT: usize = 40;

/// 任一出现就是版权页。比较时英文转小写。
const STRONG_COPYRIGHT: &[&str] = &[
    "isbn",
    "©",
    "版权所有",
    "all rights reserved",
    "图书在版编目",
    "cip数据",
    "cip 数据",
];
/// 至少两个不同的才算版权页；只有一个时提示“可能是前置页”。
const WEAK_COPYRIGHT: &[&str] = &[
    "出版社",
    "出版发行",
    "印次",
    "印刷",
    "定价",
    "责任编辑",
    "开本",
    "published by",
    "first published",
    "printed in",
    "first edition",
    "publisher",
];

/// 一章的判断材料。
pub(crate) struct ChapterFacts<'a> {
    pub title: &'a str,
    pub paragraphs: &'a [String],
    pub images: u32,
    /// 结构语义：EPUB 的 epub:type / landmarks 等。`Some(Body)` 表示明确是正文。
    pub semantic: Option<ChapterKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub kind: ChapterKind,
    pub maybe_front: bool,
}

impl Verdict {
    const fn body() -> Self {
        Self {
            kind: ChapterKind::Body,
            maybe_front: false,
        }
    }
    const fn front() -> Self {
        Self {
            kind: ChapterKind::Front,
            maybe_front: false,
        }
    }
    const fn back() -> Self {
        Self {
            kind: ChapterKind::Back,
            maybe_front: false,
        }
    }
    const fn hint() -> Self {
        Self {
            kind: ChapterKind::Body,
            maybe_front: true,
        }
    }
}

/// 内容特征的结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Evidence {
    None,
    Weak,
    Strong,
}

/// 按阅读顺序判断每章是正文、前置还是后置。
pub(crate) fn classify_chapters(
    facts: &[ChapterFacts<'_>],
    book_title: &str,
    author: Option<&str>,
) -> Vec<Verdict> {
    let sizes: Vec<u64> = facts
        .iter()
        .map(|f| f.paragraphs.iter().map(|p| char_count(p)).sum())
        .collect();
    let total: u64 = sizes.iter().sum();
    let zone_limit = (total as f64 * FRONT_ZONE_RATIO) as u64;
    let names = Names::new(book_title, author);
    let mut in_front = true;
    let mut before = 0u64;
    let mut out = Vec::with_capacity(facts.len());
    for (f, &size) in facts.iter().zip(&sizes) {
        let verdict = if in_front {
            let page = Page {
                facts: f,
                size,
                early: before <= zone_limit,
            };
            let (verdict, ends_front) = front_zone(&page, &names);
            in_front = !ends_front;
            verdict
        } else {
            after_body(f)
        };
        before += size;
        out.push(verdict);
    }
    out
}

struct Page<'f, 'a> {
    facts: &'f ChapterFacts<'a>,
    size: u64,
    /// 这一章之前的累计字数在全书 15% 以内。
    early: bool,
}

/// 前置区里的一章。返回结论和“正文是否从这一章开始”。
fn front_zone(page: &Page<'_, '_>, names: &Names) -> (Verdict, bool) {
    let f = page.facts;
    // 标题像正文章节（第X章 / Chapter N）时优先级最高：前置 / 后置语义最多降为提示。
    if matches!(f.semantic, Some(ChapterKind::Front | ChapterKind::Back))
        && is_body_heading(f.title)
    {
        return (Verdict::hint(), true);
    }
    match f.semantic {
        Some(ChapterKind::Front) => return (Verdict::front(), false),
        Some(ChapterKind::Back) => return (Verdict::back(), false),
        Some(ChapterKind::Body) => return (Verdict::body(), true),
        None => {}
    }
    if keyword_kind(f.title).is_some() {
        return (Verdict::front(), false);
    }
    if is_body_heading(f.title) {
        return (Verdict::body(), true);
    }
    let short = page.size <= SHORT_PAGE_CHARS;
    if !short {
        return (Verdict::body(), true);
    }
    if !page.early {
        return (Verdict::body(), false);
    }
    match content_evidence(f, page.size, names) {
        Evidence::Strong => (Verdict::front(), false),
        Evidence::Weak => (Verdict::hint(), false),
        Evidence::None => (Verdict::body(), false),
    }
}

/// 正文开始之后：只看结构语义和关键词，命中就是后置。
fn after_body(f: &ChapterFacts<'_>) -> Verdict {
    let back = Verdict::back();
    if is_body_heading(f.title) {
        return Verdict::body();
    }
    match f.semantic {
        Some(ChapterKind::Front | ChapterKind::Back) => back,
        Some(ChapterKind::Body) => Verdict::body(),
        None if keyword_kind_in_body(f.title).is_some() => back,
        None => Verdict::body(),
    }
}

/// 书名和作者名（去空白、小写），用来认书名页。太短的不用（一个字的书名到处都会出现）。
struct Names {
    title: Option<String>,
    author: Option<String>,
}

impl Names {
    fn new(title: &str, author: Option<&str>) -> Self {
        let norm = |s: &str| {
            let n = squash(s);
            (n.chars().count() >= 2).then_some(n)
        };
        Self {
            title: norm(title),
            author: author.and_then(norm),
        }
    }

    /// 书名、作者名在文字里出现了几个（0–2）。
    fn count_in(&self, text: &str) -> usize {
        [&self.title, &self.author]
            .into_iter()
            .flatten()
            .filter(|n| text.contains(n.as_str()))
            .count()
    }
}

fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn content_evidence(f: &ChapterFacts<'_>, size: u64, names: &Names) -> Evidence {
    if f.images > 0 && size <= COVER_MAX_CHARS {
        return Evidence::Strong;
    }
    let text = f.paragraphs.join("\n").to_lowercase();
    let strong = STRONG_COPYRIGHT.iter().any(|k| text.contains(k));
    let weak = WEAK_COPYRIGHT.iter().filter(|k| text.contains(*k)).count();
    if strong || weak >= 2 {
        return Evidence::Strong;
    }
    let toc = toc_percent(f.paragraphs);
    if toc >= TOC_FRONT_PERCENT {
        return Evidence::Strong;
    }
    // 书名页：标题和正文里同时有书名和作者名 → 前置；只有一个 → 提示
    let names_hit = if size <= TITLE_PAGE_MAX_CHARS {
        names.count_in(&squash(&format!("{}\n{text}", f.title)))
    } else {
        0
    };
    if names_hit >= 2 {
        return Evidence::Strong;
    }
    if weak == 1 || toc >= TOC_HINT_PERCENT || names_hit == 1 {
        return Evidence::Weak;
    }
    Evidence::None
}

/// 末尾是页码（阿拉伯数字或罗马数字），前面有文字。
/// 目录条目：标题 + 至少一个分隔符（空白或点线）+ 页码。页码是阿拉伯数字，或小写罗马数字
/// （前言页码，最多到 xxxix）。分隔符必须有、罗马数字只认小写合法写法，
/// 否则以 i / v / x / d 等字母结尾的普通英文行都会被当成目录条目。
static TOC_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(.*\D)[\s.·…⋯．—_\-]+(\d{1,4}|x{0,3}(?:ix|iv|v?i{0,3}))$").ok());

/// 目录条目在段落里的占比（百分比）。条目少于 `TOC_MIN_LINES` 时为 0。
fn toc_percent(paragraphs: &[String]) -> usize {
    let lines: Vec<&str> = paragraphs
        .iter()
        .flat_map(|p| p.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let hits = lines.iter().filter(|l| is_toc_line(l)).count();
    if hits < TOC_MIN_LINES || lines.is_empty() {
        return 0;
    }
    hits * 100 / lines.len()
}

/// 像目录条目：“第一章 风起 …… 3”“Chapter 2 The Road 17”，或者整行就是一个章标题。
pub(crate) fn is_toc_line(line: &str) -> bool {
    if line.chars().count() > 60 {
        return false;
    }
    if is_body_heading(line) {
        return true;
    }
    TOC_LINE
        .as_ref()
        .and_then(|re| re.captures(line))
        .filter(|c| c.get(2).is_some_and(|n| !n.as_str().is_empty()))
        .and_then(|c| c.get(1))
        .is_some_and(|m| m.as_str().chars().any(char::is_alphabetic))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paras(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    fn long_body() -> Vec<String> {
        vec!["正文很长。".repeat(500)]
    }

    struct Ch {
        title: &'static str,
        paras: Vec<String>,
        images: u32,
        semantic: Option<ChapterKind>,
    }

    fn ch(title: &'static str, paras: Vec<String>) -> Ch {
        Ch {
            title,
            paras,
            images: 0,
            semantic: None,
        }
    }

    fn run(chapters: &[Ch]) -> Vec<Verdict> {
        let facts: Vec<ChapterFacts<'_>> = chapters
            .iter()
            .map(|c| ChapterFacts {
                title: c.title,
                paragraphs: &c.paras,
                images: c.images,
                semantic: c.semantic,
            })
            .collect();
        classify_chapters(&facts, "山海旧事", Some("林知远"))
    }

    fn kinds(v: &[Verdict]) -> Vec<ChapterKind> {
        v.iter().map(|v| v.kind).collect()
    }

    use ChapterKind::{Back, Body, Front};

    #[test]
    fn copyright_page_by_content() {
        let v = run(&[
            ch("书讯", paras("ISBN 978-7-0000-0000-0\n定价：45.00元")),
            ch("风起", long_body()),
        ]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn english_rights_reserved() {
        let v = run(&[
            ch(
                "Untitled",
                paras("Copyright 2026 by Nobody. All rights reserved."),
            ),
            ch("The Road", long_body()),
        ]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn body_heading_never_front_by_content() {
        let v = run(&[
            ch(
                "第一章 出版社",
                paras("他走进出版社，看见定价牌和 ISBN 条码。"),
            ),
            ch("第二章 夜", long_body()),
        ]);
        assert_eq!(kinds(&v), [Body, Body]);
        assert!(!v[0].maybe_front);
        let v = run(&[
            ch("Chapter 1", paras("All rights reserved, he said.")),
            ch("Chapter 2", long_body()),
        ]);
        assert_eq!(kinds(&v), [Body, Body]);
    }

    #[test]
    fn one_weak_marker_is_only_a_hint() {
        let v = run(&[
            ch("说明", paras("本书由某某出版社出版。")),
            ch("风起", long_body()),
        ]);
        assert_eq!(kinds(&v), [Body, Body]);
        assert!(v[0].maybe_front);
        assert!(!v[1].maybe_front);
    }

    #[test]
    fn two_weak_markers_are_front() {
        let v = run(&[
            ch("说明", paras("某某出版社出版发行\n2026年1月第1版第1次印刷")),
            ch("风起", long_body()),
        ]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn content_rule_off_after_first_long_chapter() {
        let v = run(&[
            ch("风起", long_body()),
            ch("书讯", paras("ISBN 978-7-0000-0000-0")),
        ]);
        assert_eq!(kinds(&v), [Body, Body]);
    }

    #[test]
    fn content_rule_off_beyond_fifteen_percent() {
        // 前面三个短页（无证据）加起来超过全书 15%，第四个短页即使有 ISBN 也不判
        let short = || vec!["短。".repeat(900)];
        let v = run(&[
            ch("一", short()),
            ch("二", short()),
            ch("三", short()),
            ch("书讯", paras("ISBN 978-7-0000-0000-0")),
            ch("正文", long_body()),
        ]);
        assert_eq!(v[3].kind, Body);
    }

    #[test]
    fn image_only_cover() {
        let mut cover = ch("封", paras("山海旧事"));
        cover.images = 1;
        let v = run(&[cover, ch("风起", long_body())]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn toc_page() {
        let toc =
            paras("第一章 风起 …… 1\n第二章 云涌 …… 15\n第三章 归来 …… 30\n第四章 尾声 …… 47");
        let v = run(&[ch("篇目", toc), ch("风起", long_body())]);
        assert_eq!(kinds(&v), [Front, Body]);
        let toc = paras("Prologue 1\nThe Road 9\nThe River 23\nHome 41");
        let v = run(&[ch("In This Book", toc), ch("The Road", long_body())]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn title_page_is_hint() {
        let v = run(&[ch("扉", paras("山海旧事")), ch("风起", long_body())]);
        assert_eq!(kinds(&v), [Body, Body]);
        assert!(v[0].maybe_front);
        // 书名和作者都在（含章标题）→ 书名页，判前置
        let v = run(&[ch("山海旧事", paras("林知远 著")), ch("风起", long_body())]);
        assert_eq!(kinds(&v), [Front, Body]);
    }

    #[test]
    fn keyword_position_decides_front_or_back() {
        let v = run(&[
            ch("致谢", paras("谢谢大家。")),
            ch("第一章", long_body()),
            ch("目录", paras("第一章 1")),
            ch("作者简介", paras("林知远，作家。")),
        ]);
        assert_eq!(kinds(&v), [Front, Body, Back, Back]);
    }

    #[test]
    fn semantic_wins() {
        let mut copyright = ch("风起之前", long_body());
        copyright.semantic = Some(Front);
        let mut body = ch("献给母亲", paras("短短一句。"));
        body.semantic = Some(Body);
        let mut colophon = ch("尾页", paras("没有关键词"));
        colophon.semantic = Some(Back);
        let v = run(&[copyright, body, ch("书讯", paras("ISBN 1")), colophon]);
        assert_eq!(kinds(&v), [Front, Body, Body, Back]);
        let mut early_back = ch("尾页", paras("没有关键词"));
        early_back.semantic = Some(Back);
        assert_eq!(
            kinds(&run(&[early_back, ch("风起", long_body())])),
            [Back, Body]
        );
    }

    #[test]
    fn short_unknown_pages_keep_zone_open() {
        // 献词页（短、没证据）不结束前置区，后面的版权页仍能按内容识别
        let v = run(&[
            ch("给 A", paras("献给我的母亲。")),
            ch("书讯", paras("ISBN 978-7-0000-0000-0")),
            ch("风起", long_body()),
        ]);
        assert_eq!(kinds(&v), [Body, Front, Body]);
    }

    #[test]
    fn toc_lines() {
        assert!(is_toc_line("第一章 风起 …… 1"));
        assert!(is_toc_line("Chapter 3 The River 23"));
        assert!(is_toc_line("Preface ix"));
        assert!(!is_toc_line("2026"));
        assert!(!is_toc_line("他说了一句话。"));
        assert!(is_toc_line("Foreword .... xi"));
        assert!(is_toc_line("第二章　云涌　　17"));
    }

    #[test]
    fn plain_english_lines_are_not_toc_lines() {
        for line in [
            "I wandered lonely as a cloud",
            "Ode to the West Wind",
            "And then, at last, said I",
            "She liked the mix",
            "That floats on high o'er vales and hills",
            "Beside the lake, beneath the trees, Fluttering and dancing in the breeze. Continuous as the stars that shine And twinkle on the milky way, They stretched in never-ending line Along the margin of a bay: Ten thousand saw I at a glance, Tossing their heads in sprightly dance.",
        ] {
            assert!(!is_toc_line(line), "{line}");
        }
    }

    #[test]
    fn front_keywords_inside_the_body_need_an_exact_title() {
        let v = run(&[
            ch("第一章 风起", long_body()),
            ch("Cover Story", long_body()),
            ch("简介之外", long_body()),
            ch("Contents Under Pressure", long_body()),
            ch("版权信息", paras("ISBN 978-7-0000-0000-0")),
            ch("后记：写在最后", paras("这本书写了三年。")),
        ]);
        assert_eq!(
            kinds(&v),
            [
                ChapterKind::Body,
                ChapterKind::Body,
                ChapterKind::Body,
                ChapterKind::Body,
                ChapterKind::Back,
                ChapterKind::Back
            ]
        );
    }

    #[test]
    fn short_english_poem_before_first_chapter_is_not_front_matter() {
        let poem = paras(
            "I wandered lonely as a cloud\nThat floats on high o'er vales and hill\nWhen all at once I saw a crowd\nA host of golden daffodil\nBeside the lake, beneath the tree\nFluttering and dancing in the breeze",
        );
        let long = vec!["The water was slow that summer. ".repeat(200)];
        let v = run(&[
            ch("Daffodils", poem),
            ch("Chapter 1", long.clone()),
            ch("Chapter 2", long),
        ]);
        assert_eq!(v[0].kind, ChapterKind::Body, "{v:?}");
    }
}
