// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 精修编辑的细节规则：锁定的来源、范围标记、插入段落的台词、核账记录的状态。

mod common;
use aw_project::{CloudOutcome, Project, SegmentKind};

const BOOK: &str = "第一章 开始\n\n城门开了。\n\n林舟说：“走吧。”\n\n风停了。";

fn open(d: &tempfile::TempDir) -> (Project, i64) {
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    (p, ch)
}

#[test]
fn locking_speaker_marks_source_manual() {
    let d = tempfile::tempdir().unwrap();
    let (p, ch) = open(&d);
    let line = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    p.set_edit_locks(line, true, false).unwrap();
    let id = p.text_identity(line).unwrap();
    assert_eq!(id.speaker_source, "manual");
    assert_ne!(id.emotion_source, "manual");
    p.set_edit_locks(line, true, true).unwrap();
    assert_eq!(p.text_identity(line).unwrap().emotion_source, "manual");
    // 解锁不改来源
    p.set_edit_locks(line, false, false).unwrap();
    assert_eq!(p.text_identity(line).unwrap().speaker_source, "manual");
}

#[test]
fn saving_missing_anchor_is_not_found() {
    let d = tempfile::tempdir().unwrap();
    let (p, ch) = open(&d);
    let last = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    let err = p
        .save_anchor(Some(9999), "门响", last, last, None, None)
        .unwrap_err();
    assert!(err.to_string().contains("找不到"), "{err}");
    assert!(p.anchors(ch).unwrap().is_empty());
    p.save_anchor(None, "门响", last, last, None, None).unwrap();
    let a = p.anchors(ch).unwrap()[0].id;
    p.save_anchor(Some(a), "风停", last, last, None, None)
        .unwrap();
    assert_eq!(p.anchors(ch).unwrap()[0].name, "风停");
}

#[test]
fn inserted_paragraph_quotes_are_dialogue_like_import() {
    let d = tempfile::tempdir().unwrap();
    let (p, ch) = open(&d);
    let last = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    p.insert_paragraph(last, "苏晴说：“好吧。”").unwrap();
    let segs = p.segments(ch, 0, 100).unwrap();
    let quoted = segs.iter().find(|s| s.text_raw == "“好吧。”").unwrap();
    assert_eq!(quoted.kind, SegmentKind::Dialogue);
    let lead = segs.iter().find(|s| s.text_raw == "苏晴说：").unwrap();
    assert_eq!(lead.kind, SegmentKind::Narration);
    // 与导入时的同类台词一样：说话人待选角（来源仍是默认，不是人工）
    let imported = segs.iter().find(|s| s.text_raw == "“走吧。”").unwrap();
    assert_eq!(quoted.character_id, imported.character_id);
    assert_eq!(
        p.text_identity(quoted.id).unwrap().speaker_source,
        p.text_identity(imported.id).unwrap().speaker_source
    );
}

#[test]
fn rejecting_charged_record_explains() {
    let d = tempfile::tempdir().unwrap();
    let (p, _) = open(&d);
    let id = p.reserve_cloud_request("key", 3, 7).unwrap();
    // 服务已扣费、音频没存下：已计入花费
    p.finish_cloud_request(&id, CloudOutcome::CacheFailed)
        .unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 7);
    let err = p.resolve_cloud_charge(&id, false).unwrap_err();
    assert!(err.to_string().contains("已经计入花费"), "{err}");
    assert_eq!(p.pending_cloud_charges().unwrap().len(), 1);
    p.resolve_cloud_charge(&id, true).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 7);
    let err = p.resolve_cloud_charge(&id, true).unwrap_err();
    assert!(err.to_string().contains("找不到"), "{err}");
}
