// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 从实际项目里的台词和草稿分声，覆盖审核事务、已指定音色及重复分配。

mod common;

use aw_casting::{AssignContext, ReviewDecision, apply_review, voice_catalog};
use aw_project::{
    AgeGroup, ApplyPlan, CastingState, DraftCharacter, DraftLine, Emotion, Gender, Project,
    SegmentKind,
};
use aw_text::Lang;

fn pending(p: &Project, lines: &[DraftLine], roles: &[DraftCharacter]) {
    p.create_casting_job("本地测试", r#""Book""#).unwrap();
    // 每批只写本章的句子：按章分开存
    for ch in p.chapters().unwrap() {
        let mine: Vec<_> = lines
            .iter()
            .filter(|l| p.segment(l.segment_id).unwrap().chapter_id == ch.id)
            .cloned()
            .collect();
        let at = aw_project::BatchTarget {
            chapter_id: ch.id,
            epoch: p.chapter_casting_epoch(ch.id).unwrap(),
            next_batch: Some(1),
        };
        assert!(p.save_casting_batch(&mine, roles, at).unwrap());
    }
    p.update_casting_job(CastingState::PendingReview, None, None)
        .unwrap();
}

#[test]
fn review_separates_minor_speakers_across_narration_and_reuses_other_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 2, 3);
    let p = Project::open(&path).unwrap();
    let names = ["千里眼", "玉帝", "顺风耳", "甲将军", "乙将军", "丙将军"];
    let roles: Vec<_> = names
        .iter()
        .map(|name| DraftCharacter {
            person_id: None,
            name: name.to_string(),
            aliases: vec![],
            gender: Gender::Male,
            age: AgeGroup::Adult,
            description: String::new(),
            first_seen_segment: None,
            merge_into: vec![],
        })
        .collect();
    let lines: Vec<_> = p
        .chapters()
        .unwrap()
        .iter()
        .flat_map(|ch| p.segments(ch.id, 0, 100).unwrap())
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .zip(names)
        .map(|(s, name)| DraftLine {
            person_id: None,
            segment_id: s.id,
            speaker_name: Some(name.into()),
            emotion: Emotion::Neutral,
            intensity: 0.5,
            confidence: 1.0,
            rule_candidate: None,
            batch_no: 0,
        })
        .collect();
    assert_eq!(lines.len(), 6);
    pending(&p, &lines, &roles);
    let ctx = AssignContext {
        lang: Lang::Zh,
        local_only: true,
        catalog: voice_catalog(),
        narrator_voice: Some("qwen3:eric"),
    };
    let stats = apply_review(&p, &ReviewDecision::default(), &ctx).unwrap();
    assert_eq!(stats.voices_assigned, 6);
    let cast = p.characters().unwrap();
    let voices = names.map(|name| {
        cast.iter()
            .find(|c| c.name == name)
            .unwrap()
            .voice_id
            .as_deref()
            .unwrap()
    });
    assert_ne!(voices[0], voices[1], "千里眼和玉帝隔一句旁白，仍应分声");
    assert_ne!(voices[0], voices[2], "同场非相邻角色也应分声");
    assert_ne!(voices[1], voices[2]);
    assert!(
        voices
            .iter()
            .all(|v| v.starts_with("qwen3:") && *v != "qwen3:eric")
    );
    let (mut first, mut second) = (voices[..3].to_vec(), voices[3..].to_vec());
    first.sort_unstable();
    second.sort_unstable();
    assert_eq!(first, second, "不同章可以复用音色，无需逐个对应出场顺序");
    pending(&p, &lines, &roles);
    let again = apply_review(&p, &ReviewDecision::default(), &ctx).unwrap();
    assert_eq!(again.voices_assigned, 0);
    assert_eq!(p.characters().unwrap(), cast);

    // 仅清除一个角色的声音。其他已配角色即使与他同场，也不能被自动换声。
    let target = cast.iter().find(|c| c.name == "玉帝").unwrap().id;
    p.set_character_voice(target, None).unwrap();
    pending(&p, &lines, &roles);
    let reassigned = apply_review(&p, &ReviewDecision::default(), &ctx).unwrap();
    assert_eq!(reassigned.voices_assigned, 1);
    let updated = p.characters().unwrap();
    for c in &cast {
        let now = updated.iter().find(|u| u.id == c.id).unwrap();
        if c.id == target {
            let voice = now.voice_id.as_deref().unwrap();
            assert_ne!(voice, voices[0]);
            assert_ne!(voice, voices[2]);
        } else {
            assert_eq!(now.voice_id, c.voice_id);
        }
    }
}

#[test]
fn scene_markers_reset_both_casting_context_and_voice_relations() {
    for (narration, boundary) in [
        ("他点了点头。", false),
        ("他点了点头。次日再说。", false),
        ("* * *", true),
        ("次日，天亮了。", true),
        ("Meanwhile, at the harbor.", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let text = format!("第一章 出发\n\n“走吧。”\n\n{narration}\n\n“好。”\n\n“去哪？”\n");
        let path = common::book_from_text(dir.path(), &text);
        let p = Project::open(&path).unwrap();
        let chapter = p.chapters().unwrap()[0].id;
        let segments = p.segments(chapter, 0, 100).unwrap();
        let lines = aw_casting::lines_from_segments(&segments);
        assert_eq!(
            lines.iter().any(aw_casting::starts_scene),
            boundary,
            "{narration}"
        );
        let [a, b, c] = ["张三", "李四", "王五"].map(|name| {
            p.add_character(name, Gender::Male, AgeGroup::Adult)
                .unwrap()
        });
        let dialogue = segments.iter().filter(|s| s.kind == SegmentKind::Dialogue);
        for (s, id) in dialogue.zip([a, b, c]) {
            p.set_segment_speaker(s.id, id).unwrap();
        }
        pending(&p, &[], &[]);
        p.apply_casting_with_corrections(
            &ApplyPlan::default(),
            &|_, relations| {
                let expected = if boundary {
                    vec![(b, c, 1, 1)]
                } else {
                    vec![(a, b, 1, 1), (a, c, 0, 1), (b, c, 1, 1)]
                };
                assert_eq!(relations, expected, "{narration}");
                Vec::new()
            },
            &Default::default(),
        )
        .unwrap();
    }
}

#[test]
fn locked_dialogue_counts_once_per_turn_and_never_bridges_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 2, 4);
    let p = Project::open(&path).unwrap();
    let [a, b, c, d] = ["张三", "李四", "王五", "赵六"].map(|name| {
        p.add_character(name, Gender::Male, AgeGroup::Adult)
            .unwrap()
    });
    p.set_character_voice(a, Some("qwen3:eric")).unwrap();
    for (chapter, ids) in p
        .chapters()
        .unwrap()
        .iter()
        .zip([[a, a, b, c], [d, d, d, d]])
    {
        let dialogue = p
            .segments(chapter.id, 0, 100)
            .unwrap()
            .into_iter()
            .filter(|s| s.kind == SegmentKind::Dialogue);
        for (s, id) in dialogue.zip(ids) {
            p.set_segment_speaker(s.id, id).unwrap();
        }
    }
    pending(&p, &[], &[]);
    let stats = p
        .apply_casting_with_corrections(
            &ApplyPlan::default(),
            &|_, relations| {
                assert_eq!(relations, &[(a, b, 1, 1), (a, c, 0, 1), (b, c, 1, 1)]);
                // 即使回调错误地给已有声音的角色换声或返回重复项，也只能写一次。
                vec![
                    (a, "other".into()),
                    (b, "qwen3:dylan".into()),
                    (b, "other".into()),
                ]
            },
            &Default::default(),
        )
        .unwrap();
    assert_eq!(stats.voices_assigned, 1);
    let cast = p.characters().unwrap();
    let voice = |id| {
        cast.iter()
            .find(|c| c.id == id)
            .unwrap()
            .voice_id
            .as_deref()
    };
    assert_eq!(voice(a), Some("qwen3:eric"));
    assert_eq!(voice(b), Some("qwen3:dylan"));
}

#[test]
fn manual_scene_boundaries_split_the_voice_relation_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 1, 3);
    let p = Project::open(&path).unwrap();
    let ch = p.chapters().unwrap()[0].id;
    let roles = ["千里眼", "玉帝", "顺风耳"].map(|name| {
        p.add_character(name, Gender::Male, AgeGroup::Adult)
            .unwrap()
    });
    let lines: Vec<_> = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect();
    for (line, id) in lines.iter().zip(roles) {
        p.set_segment_speaker(line.id, id).unwrap();
    }
    p.save_scene(lines[1].id, "大殿", "", "", true).unwrap();
    pending(&p, &[], &[]);
    p.apply_casting_with_corrections(
        &ApplyPlan::default(),
        &|_, relations| {
            assert_eq!(relations, &[(roles[1], roles[2], 1, 1)]);
            vec![]
        },
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn two_speaker_scenes_compare_adjacent_and_same_scene_collisions() {
    use aw_casting::{assign_voices, assign_voices_with_relations};
    use aw_project::VoiceCandidate;
    for (names, lang, gender) in [
        (["千里眼", "玉帝"], Lang::Zh, Gender::Male),
        (["Kitty", "Lydia"], Lang::En, Gender::Female),
    ] {
        let ctx = AssignContext {
            lang,
            local_only: true,
            catalog: voice_catalog(),
            narrator_voice: None,
        };
        let roles = names
            .iter()
            .enumerate()
            .map(|(i, n)| VoiceCandidate {
                id: i as i64 + 1,
                name: n.to_string(),
                gender,
                age: AgeGroup::Adult,
                line_count: 2,
                voice_id: None,
            })
            .collect::<Vec<_>>();
        let before = assign_voices(&roles, &ctx);
        let after = assign_voices_with_relations(&roles, &ctx, &[(1, 2, 3, 3)]);
        let clashes = |results: &[(i64, String)]| {
            assert_eq!(results.len(), 2);
            let same = u32::from(results[0].1 == results[1].1);
            (same * 3, same)
        };
        eprintln!(
            "{names:?} 相邻(共3)、同场(共1) 撞音 {:?} → {:?}",
            clashes(&before),
            clashes(&after)
        );
        assert_eq!(clashes(&after), (0, 0));
    }
}
