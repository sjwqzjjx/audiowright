// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 撤销 / 重做只回写该步真正改过、且之后没被历史之外的写入改过的列；历史按差异存、按字节封顶。

mod common;
use aw_project::{Project, ReadyInfo, SegmentStatus};

const BOOK: &str = "第一章 开始\n\n城门开了。\n\n风停了。";

fn replay(p: &Project, redo: bool) {
    p.replay_edit(p.edit_revision().unwrap(), redo).unwrap();
}

fn setup() -> (tempfile::TempDir, Project, i64) {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    (d, p, id)
}

fn ready(p: &Project, id: i64, key: &str, profile: &str) {
    let rev = p.candidate(id).unwrap().rev;
    let info = ReadyInfo {
        render_key: Some(key.into()),
        model_id: None,
        model_profile: Some(profile.into()),
        duration_ms: 100,
    };
    assert!(p.mark_ready(id, rev, &info).unwrap());
}

#[test]
fn undo_keeps_voice_replaced_outside_history() {
    let (_d, p, id) = setup();
    p.set_segment_voice_override(id, Some("volc:a")).unwrap();
    ready(&p, id, "k-cloud", "volc");
    p.set_spoken_text(id, "改过的字").unwrap();
    // 云端不可用，换成本机声音（不经编辑历史）
    p.replace_voice("volc:a", "qwen3:b").unwrap();
    replay(&p, false);
    let c = p.candidate(id).unwrap();
    assert_eq!(c.voice_override.as_deref(), Some("qwen3:b"));
    assert_eq!(p.segment(id).unwrap().text_spoken, "风停了。");
    // 恢复出的就绪交给渲染器复核：按本机声音算出的键不同 → 置过时
    let checks = p.restored_ready_checks().unwrap();
    assert_eq!(checks.iter().map(|c| c.id).collect::<Vec<_>>(), [id]);
    assert!(p.settle_ready_check(id, c.rev, Some("k-local")).unwrap());
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Stale);
    assert!(p.restored_ready_checks().unwrap().is_empty());
    // 再撤销“换单句声音”：当前已不是那一步之后的值，保留本机声音
    replay(&p, false);
    assert_eq!(
        p.candidate(id).unwrap().voice_override.as_deref(),
        Some("qwen3:b")
    );
}

#[test]
fn undo_keeps_regenerate_nonce() {
    let (_d, p, id) = setup();
    ready(&p, id, "k0", "base");
    p.set_spoken_text(id, "改过的字").unwrap();
    p.bump_nonce(id).unwrap();
    let nonce = p.candidate(id).unwrap().nonce;
    assert_eq!(nonce, 1);
    replay(&p, false);
    let c = p.candidate(id).unwrap();
    assert_eq!(c.nonce, 1, "换一版的次数不应被撤销覆盖");
    assert_eq!(c.render_key.as_deref(), Some("k0"));
    // 旧键是 nonce=0 时算的，渲染器复核后置过时
    assert!(p.settle_ready_check(id, c.rev, Some("k-nonce1")).unwrap());
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Stale);
}

#[test]
fn undo_after_profile_change_is_rechecked() {
    let (_d, p, id) = setup();
    ready(&p, id, "k-base", "base");
    p.set_spoken_text(id, "改过的字").unwrap();
    // 句子已过时，换档位不会动它；撤销恢复出旧档位的就绪
    p.mark_stale_unless_profile("large").unwrap();
    replay(&p, false);
    let c = p.candidate(id).unwrap();
    assert_eq!(c.status, SegmentStatus::Ready);
    assert_eq!(p.restored_ready_checks().unwrap().len(), 1);
    assert!(p.settle_ready_check(id, c.rev, Some("k-large")).unwrap());
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Stale);
}

#[test]
fn matching_key_keeps_restored_audio() {
    let (_d, p, id) = setup();
    ready(&p, id, "k0", "base");
    p.set_spoken_text(id, "改过的字").unwrap();
    replay(&p, false);
    let c = p.candidate(id).unwrap();
    assert!(!p.settle_ready_check(id, c.rev, Some("k0")).unwrap());
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Ready);
    assert!(p.restored_ready_checks().unwrap().is_empty());
}

#[test]
fn undo_book_voice_kept_when_replaced_outside_history() {
    let (_d, p, _) = setup();
    p.set_default_voice_id(Some("volc:a")).unwrap();
    p.replace_voice("volc:a", "qwen3:b").unwrap();
    replay(&p, false);
    assert_eq!(p.default_voice_id().unwrap().as_deref(), Some("qwen3:b"));
}

fn history_bytes(path: &std::path::Path) -> (i64, i64) {
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    conn.query_row(
        "SELECT (SELECT count(*) FROM edit_log), \
         (SELECT coalesce(sum(length(prior)),0)+coalesce(sum(length(subsequent)),0) FROM edit_delta)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

#[test]
fn history_stores_only_changed_columns() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    p.set_spoken_text(id, "改字").unwrap();
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    let prior: String = conn
        .query_row(
            "SELECT prior FROM edit_delta ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!prior.contains("text_raw"), "未变的列不应记入历史：{prior}");
    assert!(prior.contains("chapter_id"));
}

#[test]
fn history_trims_by_steps_and_bytes() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    for i in 0..105 {
        p.set_spoken_text(id, &format!("第{i}版")).unwrap();
    }
    assert_eq!(history_bytes(&path).0, 100);
    let (_, total) = history_bytes(&path);
    // 字节上限：只容得下约 10 步
    let per = total / 100;
    aw_project::override_history_byte_limit(Some(per * 10 + per / 2));
    p.set_spoken_text(id, "再改一次").unwrap();
    let (steps, bytes) = history_bytes(&path);
    assert!((9..=10).contains(&steps), "按字节裁剪后剩 {steps} 步");
    assert!(bytes <= per * 10 + per / 2);
    assert!(p.edit_status().unwrap().notice.is_none());
    // 单步超过上限：不可撤销，历史清空，给出说明
    aw_project::override_history_byte_limit(Some(10));
    p.set_spoken_text(id, "大改").unwrap();
    let status = p.edit_status().unwrap();
    assert!(status.undo.is_none() && status.redo.is_none());
    assert!(status.notice.unwrap().contains("无法撤销"));
    assert_eq!(history_bytes(&path).0, 0);
    aw_project::override_history_byte_limit(None);
    p.set_spoken_text(id, "恢复").unwrap();
    assert!(p.edit_status().unwrap().notice.is_none());
}

#[test]
fn renormalize_on_open_is_not_an_undo_step() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    p.set_spoken_text(id, "改过").unwrap();
    drop(p);
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    conn.execute_batch(
        "UPDATE book SET normalizer_version=0; UPDATE segment SET normalizer_version=0;",
    )
    .unwrap();
    let p = Project::open(&path).unwrap();
    let status = p.edit_status().unwrap();
    assert!(status.undo.is_none() && status.redo.is_none());
    assert!(status.notice.unwrap().contains("规则已升级"));
    assert_eq!(history_bytes(&path).0, 0);
    let outdated: i64 = conn
        .query_row(
            "SELECT count(*) FROM segment s, book b WHERE s.kind != 'Pause' AND s.spoken_override = 0 \
             AND s.normalizer_version != b.normalizer_version",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(outdated, 0);
    drop(p);
    // 再打开不重复清空
    let p = Project::open(&path).unwrap();
    p.set_spoken_text(id, "再改").unwrap();
    drop(p);
    let p = Project::open(&path).unwrap();
    assert!(p.edit_status().unwrap().undo.is_some());
}

/// 字节上限按 UTF-8 字节算：中文一个字 3 字节，不能按字符数少算。
#[test]
fn history_bytes_count_utf8_bytes() {
    let (_d, p, id) = setup();
    let path = p.path().to_path_buf();
    p.set_spoken_text(id, &"汉".repeat(300)).unwrap();
    let conn = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    let (recorded, octets): (i64, i64) = conn
        .query_row(
            "SELECT (SELECT bytes FROM edit_log ORDER BY id DESC LIMIT 1), \
             (SELECT coalesce(sum(length(CAST(prior AS BLOB))),0) \
              + coalesce(sum(length(CAST(subsequent AS BLOB))),0) FROM edit_delta \
              WHERE edit_id = (SELECT max(id) FROM edit_log))",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(octets > 900, "改动里应有 300 个汉字的 UTF-8 字节：{octets}");
    assert_eq!(recorded, octets, "edit_log.bytes 应按字节计");
}

/// 撤销恢复出的“已就绪”复核之前，拼接（播放、导出）不能用它的旧音频。
#[test]
fn restored_ready_audio_is_not_assembled_until_rechecked() {
    let (_d, p, id) = setup();
    ready(&p, id, "k0-restored", "base");
    let file = aw_project::cache_file(p.path(), "k0-restored");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"RIFF").unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let audio = |p: &Project| {
        p.assembly_segments(ch)
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
            .audio_path
    };
    assert!(audio(&p).is_some());
    p.set_spoken_text(id, "改过的字").unwrap();
    replay(&p, false);
    assert_eq!(p.candidate(id).unwrap().status, SegmentStatus::Ready);
    assert!(audio(&p).is_none(), "待复核的恢复音频不应进拼接");
    let rev = p.candidate(id).unwrap().rev;
    assert!(!p.settle_ready_check(id, rev, Some("k0-restored")).unwrap());
    assert!(audio(&p).is_some(), "复核通过后照常拼接");
}

/// 规范化升级的说明可以由用户关掉，关掉后不再显示。
#[test]
fn edit_notice_can_be_dismissed() {
    let d = tempfile::tempdir().unwrap();
    let (path, _) = common::create(d.path(), BOOK);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let id = p.segments(ch, 0, 100).unwrap().pop().unwrap().id;
    p.set_spoken_text(id, "改过").unwrap();
    drop(p);
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute_batch("UPDATE book SET normalizer_version=0;")
        .unwrap();
    let p = Project::open(&path).unwrap();
    let before = p.edit_status().unwrap();
    assert!(before.notice.is_some());
    p.dismiss_edit_notice().unwrap();
    let after = p.edit_status().unwrap();
    assert!(after.notice.is_none());
    assert_eq!(after.revision, before.revision, "关掉说明不是一次编辑");
    drop(p);
    assert!(
        Project::open(&path)
            .unwrap()
            .edit_status()
            .unwrap()
            .notice
            .is_none()
    );
}
