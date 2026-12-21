// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 异常目录与坏数据：不 panic、不栈溢出、不静默丢章。样本都由代码现场生成。

mod common;

use std::path::{Path, PathBuf};

use aw_import::{
    ImportedBook, NodeKind, PdfExtract, PdfOutlineEntry, import_pdf_extracted, open_source,
};
use common::mobi::{MobiBook, mtoc};
use common::{EpubBuilder, leaf, toc};

/// App 里导入跑在 Swift `Task.detached` 的线程上，栈只有 512 KB；这里用更小的栈模拟最坏情况。
const SMALL_STACK: usize = 256 * 1024;

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(f)
        .expect("起线程")
        .join()
        .expect("线程里 panic 了")
}

fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("临时目录");
    let p = dir.path().join(name);
    std::fs::write(&p, bytes).expect("写文件");
    (dir, p)
}

fn open(name: &str, bytes: &[u8]) -> ImportedBook {
    let (_d, p) = write(name, bytes);
    open_source(&p).expect("导入")
}

fn chapter_titles(book: &ImportedBook) -> Vec<String> {
    book.preview.chapters().map(|c| c.title.clone()).collect()
}

fn volume_titles(book: &ImportedBook) -> Vec<String> {
    book.preview
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Volume)
        .map(|n| n.title.clone())
        .collect()
}

fn paras_of(book: &ImportedBook, title: &str) -> Vec<String> {
    let node = book
        .preview
        .chapters()
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("找不到章 {title}：{:?}", chapter_titles(book)));
    book.chapter_paragraphs(node).to_vec()
}

#[test]
fn mobi_ncx_parent_indices_survive_dropped_entries() {
    // 第一条目录项标题为空（真实书里常见），读取器会丢掉它；后面条目的父项（tag 21）是原始序号。
    let b = MobiBook::new("书", "某", "zh")
        .body(r#"<p id="pre">卷首。</p>"#)
        .body(r#"<h1 id="v1">第一卷</h1><h2 id="a">第一章</h2><p>甲。</p><h2 id="b">第二章</h2><p>乙。</p>"#)
        .body(r#"<h1 id="v2">第二卷</h1><h2 id="c">第三章</h2><p>丙。</p>"#)
        .toc(vec![
            mtoc("", 0, "pre"),
            mtoc("第一卷", 0, "v1"),
            mtoc("第一章", 1, "a"),
            mtoc("第二章", 1, "b"),
            mtoc("第二卷", 0, "v2"),
            mtoc("第三章", 1, "c"),
        ]);
    for (name, bytes) in [("p.mobi", b.mobi6()), ("p.azw3", b.azw3())] {
        let book = open(name, &bytes);
        assert_eq!(volume_titles(&book), ["第一卷", "第二卷"], "{name}");
        for (t, p) in [("第一章", "甲。"), ("第二章", "乙。"), ("第三章", "丙。")] {
            assert_eq!(paras_of(&book, t), [p], "{name}");
        }
    }
}

#[test]
fn mobi_ncx_parent_pointing_past_the_end_does_not_panic() {
    // 前面丢掉多条后，原始父项序号会超出过滤后的条目数。
    let b = MobiBook::new("书", "某", "zh")
        .body(r#"<p id="x1">一</p><p id="x2">二</p><p id="x3">三</p>"#)
        .body(r#"<h1 id="v1">第一卷</h1><h2 id="a">第一章</h2><p>甲。</p>"#)
        .body(r#"<h2 id="b">第二章</h2><p>乙。</p><h2 id="c">第三章</h2><p>丙。</p>"#)
        .toc(vec![
            mtoc("", 0, "x1"),
            mtoc("", 0, "x2"),
            mtoc("", 0, "x3"),
            mtoc("第一卷", 0, "v1"),
            mtoc("第一章", 1, "a"),
            mtoc("第二章", 1, "b"),
            mtoc("第三章", 1, "c"),
        ]);
    for (name, bytes) in [("q.mobi", b.mobi6()), ("q.azw3", b.azw3())] {
        let book = open(name, &bytes);
        for (t, p) in [("第一章", "甲。"), ("第二章", "乙。"), ("第三章", "丙。")] {
            assert_eq!(paras_of(&book, t), [p], "{name}");
        }
    }
}

const DEEP: usize = 3000;

#[test]
fn mobi_deep_toc_chain_does_not_overflow_the_stack() {
    let body: String = (0..DEEP)
        .map(|i| format!(r#"<h2 id="a{i}">第{i}节</h2><p>正文{i}。</p>"#))
        .collect();
    let toc: Vec<_> = (0..DEEP)
        .map(|i| mtoc(&format!("第{i}节"), i as u32, &format!("a{i}")))
        .collect();
    let b = MobiBook::new("深目录", "某", "zh").body(&body).toc(toc);
    for (name, bytes) in [("deep.mobi", b.mobi6()), ("deep.azw3", b.azw3())] {
        let (_d, p) = write(name, &bytes);
        let book = on_small_stack(move || open_source(&p).expect("导入"));
        let all: Vec<String> = book.paragraphs.to_vec();
        assert!(
            all.iter().any(|p| p == "正文2999。"),
            "{name}：最后一节正文丢了"
        );
    }
}

#[test]
fn epub_deeply_nested_nav_does_not_overflow_the_stack() {
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("deep.epub");
    let out = path.clone();
    // 测试自己的样本构造器是递归的，放到大栈线程里跑；被测的导入仍在小栈线程。
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            let mut body = String::new();
            for i in 0..DEEP {
                body.push_str(&format!(r#"<h2 id="a{i}">第{i}节</h2><p>正文{i}。</p>"#));
            }
            let mut nested = leaf(
                &format!("第{}节", DEEP - 1),
                &format!("c.xhtml#a{}", DEEP - 1),
            );
            for i in (0..DEEP - 1).rev() {
                nested = toc(
                    &format!("第{i}节"),
                    Some(&format!("c.xhtml#a{i}")),
                    vec![nested],
                );
            }
            EpubBuilder::new("深目录")
                .file("c.xhtml", &body)
                .nav(vec![nested.clone()])
                .ncx(vec![nested])
                .write(&out);
        })
        .expect("起线程")
        .join()
        .expect("构造样本");
    let book = on_small_stack(move || open_source(&path).expect("导入"));
    let all: Vec<String> = book.paragraphs.to_vec();
    assert!(all.iter().any(|p| p == "正文2999。"), "最后一节正文丢了");
}

#[test]
fn pdf_deep_outline_does_not_overflow_the_stack() {
    let pages: Vec<String> = (0..DEEP).map(|i| format!("第{i}节\n正文{i}。")).collect();
    let outline = (0..DEEP)
        .map(|i| PdfOutlineEntry {
            title: format!("第{i}节"),
            page_index: i as u32,
            depth: i as u32,
        })
        .collect();
    let extract = PdfExtract {
        pages,
        outline,
        title: None,
        author: None,
    };
    let book = on_small_stack(move || {
        import_pdf_extracted(Path::new("deep.pdf"), &extract).expect("组装")
    });
    let all: Vec<String> = book.paragraphs.to_vec();
    assert!(
        all.iter().any(|p| p.contains("正文2999。")),
        "最后一节正文丢了"
    );
}

/// 解析中途 panic 时的兜底提示（见 `aw_import::guarded`）。
const PANIC_MESSAGE: &str = "文件已损坏：读取时遇到无法处理的内容，无法导入";

#[test]
fn panics_inside_import_become_chinese_errors() {
    let err = aw_import::guarded(|| -> Result<(), aw_import::ImportError> {
        panic!("internal index out of bounds")
    })
    .expect_err("应转成错误");
    assert_eq!(err.to_string(), PANIC_MESSAGE);
}

/// 极简伪随机数（不引入依赖，结果可复现）。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize
    }
}

/// 对合法样本随机翻转字节：只允许成功或给出普通的中文错误，不允许走到 panic 兜底，也不能卡住。
#[test]
fn random_byte_flips_never_panic() {
    let long = "山那边的风吹了一夜。".repeat(300);
    let b = MobiBook::new("书", "某", "zh")
        .body(r#"<div id="copy"><p>ISBN 978-7-0000-0000-0</p></div>"#)
        .body(&format!(
            r#"<h1 id="v1">第一卷</h1><h2 id="a">第一章</h2><p>{long}</p>"#
        ))
        .body(&format!(r#"<h2 id="b">第二章</h2><p>{long}</p>"#))
        .toc(vec![
            mtoc("版权", 0, "copy"),
            mtoc("第一卷", 0, "v1"),
            mtoc("第一章", 1, "a"),
            mtoc("第二章", 1, "b"),
        ]);
    let started = std::time::Instant::now();
    let mut rng = Lcg(20_261_220);
    for (name, original) in [("f.mobi", b.mobi6()), ("f.azw3", b.azw3())] {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join(name);
        for round in 0..300 {
            let mut bytes = original.clone();
            for _ in 0..1 + rng.next() % 8 {
                let at = rng.next() % bytes.len();
                bytes[at] = rng.next() as u8;
            }
            std::fs::write(&path, &bytes).expect("写文件");
            if let Err(e) = open_source(&path) {
                assert_ne!(
                    e.to_string(),
                    PANIC_MESSAGE,
                    "{name} 第 {round} 轮触发了 panic"
                );
            }
        }
    }
    assert!(started.elapsed().as_secs() < 60, "随机样本导入太慢");
}
