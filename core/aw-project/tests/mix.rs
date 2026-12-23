// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;
use aw_project::{Project, SegmentKind};

#[test]
fn mix_anchors_follow_edits_without_touching_speech() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(
        dir.path(),
        "第一章 客栈\n　　雨下得很大。有人敲门。小二起身。\n第二章 夜\n　　雨停了。\n",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let lines: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Narration)
        .collect();
    let (a, b) = (lines[0].id, lines[1].id);
    let rev = p.edit_status().unwrap().revision;
    let before = p.candidate(a).unwrap().rev;
    let id = p.save_mix_row(rev, None, a, b, "{}").unwrap();
    assert!(p.save_mix_row(rev, Some(id), a, b, "{}").is_err());
    assert_eq!(p.candidate(a).unwrap().rev, before);
    let track = || {
        let row = p.mix_rows(ch).unwrap().remove(0);
        (row.first.map(|a| a.id), row.last.map(|a| a.id))
    };
    assert_eq!(track().1, Some(b));
    p.remove_sentence(b, true).unwrap();
    assert_eq!(track().1, Some(a));
    p.replay_edit(p.edit_status().unwrap().revision, false)
        .unwrap();
    assert_eq!(track().1, Some(b));
    p.remove_sentence(b, false).unwrap();
    assert_eq!(track(), (Some(a), Some(a)));
    p.replay_edit(p.edit_status().unwrap().revision, false)
        .unwrap();
    assert_eq!(track().1, Some(b));
    p.delete_mix_row(p.edit_status().unwrap().revision, id)
        .unwrap();
    assert!(p.mix_rows(ch).unwrap().is_empty());
    p.replay_edit(p.edit_status().unwrap().revision, false)
        .unwrap();
    assert_eq!(
        Project::open(&path).unwrap().mix_rows(ch).unwrap()[0]
            .first
            .map(|x| x.id),
        Some(a)
    );
}

/// S1：删除锚点句时起点往后、终点往前找，跟随场景的不跨场；移不了就悬空，全部可撤销。
#[test]
fn deleting_an_anchor_moves_it_to_the_nearest_sentence_in_range() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(
        dir.path(),
        "第一章 客栈\n　　雨下得很大。有人敲门。小二起身。掌柜抬头。\n第二章 夜\n　　雨停了。\n",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let ids: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Narration)
        .map(|s| s.id)
        .collect();
    let rev = || p.edit_status().unwrap().revision;
    let config = |mode: &str| format!(r#"{{"range_mode":"{mode}"}}"#);
    let save = |mode: &str, a: usize, b: usize| {
        p.save_mix_row(rev(), None, ids[a], ids[b], &config(mode))
            .unwrap()
    };
    let range = save("range", 1, 3);
    let single = save("range", 1, 1);
    let scene = save("scene", 1, 1);
    let once = save("once", 1, 1);
    p.save_scene(ids[2], "堂内", "", "", false).unwrap();
    let anchors = |id: i64| {
        let rows = p.mix_rows(ch).unwrap();
        let row = rows.into_iter().find(|r| r.id == id).unwrap();
        (row.first.map(|a| a.id), row.last.map(|a| a.id))
    };
    p.remove_sentence(ids[1], false).unwrap();
    assert_eq!(anchors(range), (Some(ids[2]), Some(ids[3])));
    assert_eq!(anchors(single), (None, None));
    assert_eq!(anchors(scene), (None, None), "不跨到下一场");
    assert_eq!(anchors(once), (Some(ids[2]), Some(ids[2])));
    p.remove_sentence(ids[3], false).unwrap();
    assert_eq!(anchors(range), (Some(ids[2]), Some(ids[2])));
    p.replay_edit(rev(), false).unwrap();
    p.replay_edit(rev(), false).unwrap();
    for id in [single, scene, once] {
        assert_eq!(anchors(id), (Some(ids[1]), Some(ids[1])));
    }
    assert_eq!(anchors(range), (Some(ids[1]), Some(ids[3])));
}

/// 删除场景首句：场景从它剩下的第一句开始，前一场的跟随场景音轨不盖过来，可撤销。
#[test]
fn deleting_the_first_sentence_of_a_scene_keeps_the_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(
        dir.path(),
        "第一章 客栈\n　　雨下得很大。有人敲门。小二起身。掌柜抬头。\n第二章 夜\n　　雨停了。\n",
    );
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let ids: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Narration)
        .map(|s| s.id)
        .collect();
    let rev = || p.edit_status().unwrap().revision;
    p.save_scene(ids[1], "堂内", "夜", "小二", false).unwrap();
    let config = r#"{"range_mode":"scene"}"#;
    p.save_mix_row(rev(), None, ids[0], ids[0], config).unwrap();
    p.save_mix_row(rev(), None, ids[1], ids[1], config).unwrap();
    let ends = || -> Vec<_> {
        let rows = p.mix_rows(ch).unwrap();
        rows.iter()
            .map(|r| (r.first.map(|a| a.id), r.scene_end.map(|a| a.id)))
            .collect()
    };
    let before = ends();
    assert_eq!(before[0], (Some(ids[0]), Some(ids[0])));
    p.remove_sentence(ids[1], false).unwrap();
    assert_eq!(p.scene_boundaries(ch).unwrap(), [ids[2]]);
    assert_eq!(p.scenes(ch).unwrap()[0].place, "堂内");
    assert_eq!(
        ends(),
        [(Some(ids[0]), Some(ids[0])), (Some(ids[2]), Some(ids[3]))]
    );
    p.replay_edit(rev(), false).unwrap();
    assert_eq!(p.scene_boundaries(ch).unwrap(), [ids[1]]);
    assert_eq!(ends(), before);
    // 后一句已是另一场的开头：只有一句的场景随句子消失，另一场不动。
    p.save_scene(ids[2], "后院", "", "", false).unwrap();
    p.remove_sentence(ids[1], false).unwrap();
    assert_eq!(p.scene_boundaries(ch).unwrap(), [ids[2]]);
    assert_eq!(ends()[0], (Some(ids[0]), Some(ids[0])));
    assert_eq!(ends()[1], (None, None), "没有句子可跟，悬空并列出");
}
