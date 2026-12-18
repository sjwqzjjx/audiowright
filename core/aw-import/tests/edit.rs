// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 预览编辑：每个操作都返回新的预览，原预览不变。

use aw_import::{
    ChapterKind, EditError, ImportedBook, NodeKind, merge_into_previous, open_source, rename,
    set_kind, set_narrate, split_at,
};

/// 两卷：第一卷（甲、乙），第二卷（丙）；每章 3 段。
fn book() -> ImportedBook {
    let mut s = String::new();
    for (v, chapters) in [
        ("第一卷", vec!["第一章 甲", "第二章 乙"]),
        ("第二卷", vec!["第三章 丙"]),
    ] {
        s.push_str(&format!("{v}\n"));
        for c in chapters {
            s.push_str(&format!("{c}\n"));
            for i in 0..3 {
                s.push_str(&format!("{c}的第{i}段。\n"));
            }
        }
    }
    let dir = tempfile::tempdir().expect("临时目录");
    let path = dir.path().join("b.txt");
    std::fs::write(&path, s).expect("写文件");
    open_source(&path).expect("导入")
}

fn id_of(b: &ImportedBook, title: &str) -> u32 {
    b.preview
        .nodes
        .iter()
        .find(|n| n.title == title)
        .expect("节点")
        .id
}

fn layout(b: &ImportedBook) -> Vec<(NodeKind, String, Option<String>, u32)> {
    b.preview
        .nodes
        .iter()
        .map(|n| {
            let parent = n
                .parent
                .and_then(|p| b.preview.node(p))
                .map(|p| p.title.clone());
            (
                n.kind,
                n.title.clone(),
                parent,
                n.paragraphs.end - n.paragraphs.start,
            )
        })
        .collect()
}

#[test]
fn merge_keeps_previous_title() {
    let b = book();
    let before = b.preview.clone();
    let merged = merge_into_previous(&b, id_of(&b, "第二章 乙")).expect("合并");
    assert_eq!(b.preview, before, "原预览不变");
    let ch: Vec<_> = merged.preview.chapters().collect();
    assert_eq!(ch.len(), 2);
    assert_eq!(ch[0].title, "第一章 甲");
    assert_eq!(ch[0].paragraphs.end - ch[0].paragraphs.start, 6);
    let vol = merged.preview.node(id_of(&b, "第一卷")).expect("卷");
    assert_eq!(vol.char_count, ch[0].char_count);
}

#[test]
fn split_creates_new_chapter_after() {
    let b = book();
    let split = split_at(&b, id_of(&b, "第一章 甲"), 1, "新章").expect("拆分");
    let l = layout(&split);
    assert_eq!(
        l[1],
        (
            NodeKind::Chapter,
            "第一章 甲".into(),
            Some("第一卷".into()),
            1
        )
    );
    assert_eq!(
        l[2],
        (NodeKind::Chapter, "新章".into(), Some("第一卷".into()), 2)
    );
    let new = split
        .preview
        .nodes
        .iter()
        .find(|n| n.title == "新章")
        .expect("新章");
    assert!(
        b.preview.nodes.iter().all(|n| n.id != new.id),
        "新章用新的 id"
    );
}

#[test]
fn volume_to_chapter_promotes_children() {
    let b = book();
    let out = set_kind(&b, id_of(&b, "第一卷"), NodeKind::Chapter).expect("改成章");
    let l = layout(&out);
    assert_eq!(l[0], (NodeKind::Chapter, "第一卷".into(), None, 0));
    assert_eq!(l[1].2, None);
    assert_eq!(l[2].2, None);
    assert_eq!(l[4].2, Some("第二卷".into()));
    assert!(out.preview.has_volumes);
}

#[test]
fn chapter_to_volume_adopts_following() {
    let b = book();
    let out = set_kind(&b, id_of(&b, "第二章 乙"), NodeKind::Volume).expect("改成卷");
    let l = layout(&out);
    // 原章变成卷，它的正文成为卷下同名第一章；后面直到下一个卷的章都归它
    assert_eq!(l[2], (NodeKind::Volume, "第二章 乙".into(), None, 0));
    assert_eq!(
        l[3],
        (
            NodeKind::Chapter,
            "第二章 乙".into(),
            Some("第二章 乙".into()),
            3
        )
    );
    assert_eq!(l[4].0, NodeKind::Volume);
    assert_eq!(l[5].2, Some("第二卷".into()));
}

#[test]
fn set_narrate_and_rename() {
    let b = book();
    let id = id_of(&b, "第三章 丙");
    let out = set_narrate(&b, id, false).expect("不朗读");
    assert!(!out.preview.node(id).expect("章").narrate);
    let out = rename(&out, id, "  丙章  ").expect("改名");
    assert_eq!(out.preview.node(id).expect("章").title, "丙章");
    let vol = id_of(&b, "第一卷");
    let out = set_narrate(&b, vol, false).expect("整卷不朗读");
    assert!(
        out.preview
            .nodes
            .iter()
            .filter(|n| n.parent == Some(vol))
            .all(|n| !n.narrate)
    );
    let _ = ChapterKind::Body;
}

#[test]
fn invalid_edits_are_rejected() {
    let b = book();
    let first = id_of(&b, "第一章 甲");
    assert!(matches!(
        merge_into_previous(&b, first),
        Err(EditError::Invalid(_))
    ));
    assert!(matches!(
        merge_into_previous(&b, id_of(&b, "第一卷")),
        Err(EditError::Invalid(_))
    ));
    assert!(matches!(
        merge_into_previous(&b, 999),
        Err(EditError::NoSuchNode(999))
    ));
    assert!(matches!(
        split_at(&b, first, 0, "x"),
        Err(EditError::Invalid(_))
    ));
    assert!(matches!(
        split_at(&b, first, 3, "x"),
        Err(EditError::Invalid(_))
    ));
    assert!(matches!(
        split_at(&b, first, 1, "  "),
        Err(EditError::Invalid(_))
    ));
    assert!(matches!(rename(&b, first, ""), Err(EditError::Invalid(_))));
    assert!(matches!(
        set_narrate(&b, 999, true),
        Err(EditError::NoSuchNode(999))
    ));
}
