// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_ffi::{AgeGroup, Gender, Project, SegmentKind, VoiceEngineKind, VoiceInfo};
use std::sync::atomic::AtomicBool;

fn custom(id: &str) -> VoiceInfo {
    VoiceInfo {
        id: id.into(),
        engine: VoiceEngineKind::Local,
        display_name: "本机自定义".into(),
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        languages: vec!["zh".into()],
        style: String::new(),
        supports_emotion: false,
    }
}

#[test]
fn whole_book_comparison_is_read_only_and_respects_scene_and_sentence_edits() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("书.txt");
    let text = concat!(
        "第一章 相遇\n\n“走吧。”\n\n“等等。”\n\n“好。”\n\n",
        "“去哪？”\n\n“出发。”\n\n“快来。”\n\n",
        "第二章 重逢\n\n“你好。”\n\n“再见。”\n\n次日，天亮了。\n\n“他呢？”\n",
    );
    std::fs::write(&src, text).unwrap();
    let book = aw_import::open_source(&src).unwrap();
    let dest = dir.path().join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Flat,
        language: Some(aw_text::Lang::Zh),
    };
    aw_project::create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    let p = Project::open(dest.to_string_lossy().into_owned()).unwrap();
    let [a, b, c] = ["甲", "乙", "丙"].map(|name| {
        p.add_character(name.into(), Gender::Male, AgeGroup::Adult)
            .unwrap()
    });
    let chapters = p.chapters().unwrap();
    assert_eq!(chapters.len(), 2);
    let lines: Vec<_> = chapters
        .iter()
        .flat_map(|ch| p.segments(ch.id, 0, 100).unwrap())
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .map(|s| s.id)
        .collect();
    // 甲连说两句只算一轮。人工场界、单句覆盖、换章和次日旁白分别切断关系。
    assert_eq!(lines.len(), 9);
    for (&line, id) in lines.iter().zip([a, a, b, c, a, b, c, b, a]) {
        p.set_segment_speaker(line, id).unwrap();
    }
    p.save_scene(lines[3], "码头".into(), String::new(), String::new(), true)
        .unwrap();
    p.set_segment_voice_override(lines[4], Some("单句".into()))
        .unwrap();
    p.set_character_voice(a, Some("clone:甲".into())).unwrap();
    p.set_default_voice_id(Some("旁白".into())).unwrap();
    let before = p.characters().unwrap();
    let plans = p
        .voice_assignment_plans(vec![custom("旁白"), custom("clone:甲")], true)
        .unwrap();
    for plan in [plans.greedy, plans.local_swap] {
        assert_eq!(plan.roles.len(), 3);
        assert!(
            plan.roles
                .iter()
                .all(|r| r.voice_id.as_deref() == Some("clone:甲"))
        );
        assert_eq!(plan.roles.iter().filter(|r| r.locked).count(), 1);
        assert_eq!((plan.adjacent_collisions, plan.scene_collisions), (2, 2));
        assert_eq!(plan.conflicts.len(), 2);
        assert_eq!(
            plan.conflicts
                .iter()
                .map(|c| (c.character_id, c.other_character_id))
                .collect::<Vec<_>>(),
            [(a, Some(b)), (b, Some(c))]
        );
    }
    let empty = p.voice_assignment_plans(vec![], true).unwrap().local_swap;
    assert_eq!(empty.conflicts.len(), 3);
    assert_eq!(
        empty.roles.iter().filter(|r| r.voice_id.is_none()).count(),
        2
    );
    assert_eq!(before, p.characters().unwrap());
    let trial = p
        .recast_voice_plans(vec![custom("新声音")], true, vec![a], None)
        .unwrap();
    let lead = trial
        .local_swap
        .roles
        .iter()
        .find(|r| r.character_id == a)
        .unwrap();
    assert!(!lead.locked);
    assert_eq!(lead.voice_id.as_deref(), Some("新声音"));
    // 书没设默认声音时，旁白实际用渲染器的兜底声音，不能再分给角色
    p.set_default_voice_id(None).unwrap();
    let free = |fallback: Option<&str>| {
        p.recast_voice_plans(
            vec![custom("兜底")],
            true,
            vec![a],
            fallback.map(Into::into),
        )
        .unwrap()
        .local_swap
    };
    assert!(free(None).roles.iter().any(|r| r.voice_id.is_some()));
    let kept = free(Some("兜底"));
    assert!(kept.roles.iter().all(|r| r.voice_id.is_none()));
    assert_eq!(kept.conflicts.len(), 3);
    assert_eq!(before, p.characters().unwrap());
    assert_eq!(
        p.segment(lines[4]).unwrap().voice_override.as_deref(),
        Some("单句")
    );
}
