// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! M2 验收（§10.4）的导入样本：现场生成中英文各一份 MOBI6 与 AZW3（封面、版权页、目录、正文、后记），
//! 外加一份带 DRM 标志的 MOBI；先在 Rust 这一层检查分章与“默认不朗读”，再写到
//! `AW_ACCEPTANCE_OUT/import-samples/`，交给 App 的 M2ImportAcceptanceTests 经导入向导再查一遍。
//! 只在 `AW_ACCEPTANCE=1` 时跑（scripts/m2-acceptance.sh）。文字都是自制的。

mod common;

use std::path::{Path, PathBuf};

use aw_import::{ChapterKind, ImportError, ImportedBook, open_source};
use common::mobi::{MobiBook, mtoc};

/// 正文足够长：内容特征只看短页，正文第一章不能因为长度被误判。
fn long_zh(s: &str) -> String {
    format!("<p>{}</p>", s.repeat(120))
}

fn long_en(s: &str) -> String {
    format!("<p>{}</p>", s.repeat(80))
}

fn zh_book() -> MobiBook {
    MobiBook::new("灯塔守夜人", "沈远舟", "zh")
        .body(r#"<div id="cover"><p>灯塔守夜人</p><img recindex="00001"/></div>"#)
        .body(r#"<div id="copy"><h2>版权信息</h2><p>书名：灯塔守夜人</p><p>ISBN 978-7-0000-1111-2</p><p>版权所有 侵权必究</p><p>定价：38.00元</p></div>"#)
        .body(r#"<div id="toc"><h2>目录</h2><p>第一章 起雾 …… 1</p><p>第二章 回港 …… 15</p><p>后记 …… 30</p></div>"#)
        .body(&format!(
            r#"<h2 id="c1">第一章 起雾</h2>{}<p>“今晚的雾比往年都大。”老周说。</p>"#,
            long_zh("海面上起了雾，灯塔的光一圈一圈扫过去。")
        ))
        .body(&format!(
            r#"<h2 id="c2">第二章 回港</h2>{}<p>“船回来了！”阿岚喊道。</p>"#,
            long_zh("天亮以后，渔船一条一条地靠了岸。")
        ))
        .body(r#"<h2 id="after">后记</h2><p>写这本书的时候，我在海边住了一年。</p>"#)
        .toc(vec![
            mtoc("封面", 0, "cover"),
            mtoc("版权信息", 0, "copy"),
            mtoc("目录", 0, "toc"),
            mtoc("第一章 起雾", 0, "c1"),
            mtoc("第二章 回港", 0, "c2"),
            mtoc("后记", 0, "after"),
        ])
}

fn en_book() -> MobiBook {
    MobiBook::new("The Lighthouse Keeper", "Mara Vale", "en")
        .body(r#"<div id="cover"><p>The Lighthouse Keeper</p><img recindex="00001"/></div>"#)
        .body(r#"<div id="copy"><h1>Copyright</h1><p>Copyright © 2026 Mara Vale. All rights reserved.</p><p>ISBN 978-0-00-000000-0</p></div>"#)
        .body(r#"<div id="toc"><h1>Contents</h1><p>Chapter 1 Fog 1</p><p>Chapter 2 Harbour 14</p><p>Afterword 28</p></div>"#)
        .body(&format!(
            r#"<h1 id="c1">Chapter 1: Fog</h1>{}<p>“The fog is thicker than ever tonight,” said Joe.</p>"#,
            long_en("The fog rolled in from the sea and the lamp turned slowly. ")
        ))
        .body(&format!(
            r#"<h1 id="c2">Chapter 2: Harbour</h1>{}<p>“The boats are back!” Lan cried.</p>"#,
            long_en("At dawn the boats came into the harbour one by one. ")
        ))
        .body(r#"<h1 id="after">Afterword</h1><p>I lived by the sea for a year while writing this book.</p>"#)
        .toc(vec![
            mtoc("Cover", 0, "cover"),
            mtoc("Copyright", 0, "copy"),
            mtoc("Contents", 0, "toc"),
            mtoc("Chapter 1: Fog", 0, "c1"),
            mtoc("Chapter 2: Harbour", 0, "c2"),
            mtoc("Afterword", 0, "after"),
        ])
}

fn with_cover(mut b: MobiBook) -> MobiBook {
    b.cover = Some(b"\xFF\xD8\xFF\xE0cover".to_vec());
    b
}

/// (标题, 是否朗读)，按书中顺序。
fn chapters(book: &ImportedBook) -> Vec<(String, bool, ChapterKind)> {
    book.preview
        .chapters()
        .map(|c| (c.title.clone(), c.narrate, c.chapter_kind))
        .collect()
}

fn check(name: &str, book: &ImportedBook, body: &[&str]) {
    let all = chapters(book);
    println!("M2-IMPORT rust {name}: {all:?}");
    let narrated: Vec<&str> = all.iter().filter(|c| c.1).map(|c| c.0.as_str()).collect();
    assert_eq!(narrated, body, "{name}：朗读的章应正好是正文章");
    for (title, narrate, kind) in &all {
        if !*narrate {
            assert_ne!(*kind, ChapterKind::Body, "{name}：{title} 不朗读却标成正文");
        } else {
            assert_eq!(*kind, ChapterKind::Body, "{name}：{title} 朗读却不是正文");
        }
    }
    assert!(
        all.iter().any(|c| !c.1 && c.2 == ChapterKind::Back),
        "{name}：后记应标为后置页"
    );
}

fn out_dir() -> Option<PathBuf> {
    if std::env::var("AW_ACCEPTANCE").ok().as_deref() != Some("1") {
        return None;
    }
    let base = std::env::var("AW_ACCEPTANCE_OUT")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("import-samples");
    std::fs::create_dir_all(&dir).expect("建样本目录");
    Some(dir)
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).expect("写样本");
    p
}

#[test]
fn m2_acceptance_mobi_azw3_samples() {
    let Some(dir) = out_dir() else {
        println!("M2 验收样本只在 AW_ACCEPTANCE=1 时生成");
        return;
    };
    let zh_body = ["第一章 起雾", "第二章 回港"];
    let en_body = ["Chapter 1: Fog", "Chapter 2: Harbour"];
    let samples = [
        ("zh.mobi", with_cover(zh_book()).mobi6(), &zh_body[..]),
        ("zh.azw3", with_cover(zh_book()).azw3(), &zh_body[..]),
        ("en.mobi", with_cover(en_book()).mobi6(), &en_body[..]),
        ("en.azw3", with_cover(en_book()).azw3(), &en_body[..]),
    ];
    for (name, bytes, body) in samples {
        let path = write(&dir, name, &bytes);
        let book = open_source(&path).expect("导入");
        check(name, &book, body);
    }

    let mut drm = zh_book();
    drm.encryption = 2;
    let path = write(&dir, "drm.mobi", &drm.mobi6());
    let err = open_source(&path).expect_err("有 DRM 应拒绝");
    assert!(matches!(err, ImportError::Protected), "{err:?}");
    println!("M2-IMPORT rust drm.mobi: {err}");
}
