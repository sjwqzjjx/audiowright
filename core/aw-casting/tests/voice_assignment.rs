// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_casting::VoiceEngineKind;
use aw_casting::voice_assignment::{AssignmentVoice, compare_assignments};
use aw_project::{AgeGroup, Gender, VoiceCandidate};
use aw_text::Lang;

fn role(id: i64, line_count: u32, age: AgeGroup) -> VoiceCandidate {
    VoiceCandidate {
        id,
        name: format!("角色{id}"),
        gender: Gender::Male,
        age,
        line_count,
        voice_id: None,
    }
}

fn voice(id: &str) -> AssignmentVoice {
    AssignmentVoice {
        id: id.to_owned(),
        gender: Gender::Male,
        age: AgeGroup::Adult,
        engine: VoiceEngineKind::Local,
        languages: vec!["zh-CN".into()],
        style: "低沉".into(),
    }
}

#[test]
fn child_without_suitable_voice_stays_unassigned() {
    let mut elder = voice("qwen3:uncle_fu");
    elder.age = AgeGroup::Elder;
    let plans = compare_assignments(
        &[role(1, 20, AgeGroup::Child)],
        &[elder],
        Lang::Zh,
        None,
        true,
        &[],
    );
    for plan in [plans.greedy, plans.local_swap] {
        assert_eq!(plan.roles[0].voice_id, None);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].character_id, 1);
        assert_eq!(plan.conflicts[0].other_character_id, None);
    }
}

#[test]
fn swapping_two_roles_escapes_a_single_change_local_minimum() {
    // 甲乙、丙丁各交谈五轮。贪心先分开乙丙，导致乙丁撞三次。
    // 单换任意一人都会新增五次撞音；交换丙丁后只剩乙丙撞一次。
    let mut roles = [1, 2, 3, 4].map(|id| role(id, 11 - id as u32, AgeGroup::Adult));
    let mut voices = [voice("甲音"), voice("乙音")];
    let mut edges = [(1, 2, 5, 5), (2, 3, 1, 1), (2, 4, 3, 3), (3, 4, 5, 5)];
    let plans = compare_assignments(&roles, &voices, Lang::Zh, None, true, &edges);
    assert_eq!(plans.greedy.adjacent_collisions, 3);
    assert_eq!(plans.local_swap.adjacent_collisions, 1);
    assert_eq!(plans.local_swap.scene_collisions, 1);
    assert_eq!(plans.local_swap.conflicts.len(), 1);
    let clash = &plans.local_swap.conflicts[0];
    assert_eq!(
        (
            clash.character_id,
            clash.other_character_id,
            clash.turns,
            clash.scenes
        ),
        (2, Some(3), 1, 1)
    );
    roles.reverse();
    edges.reverse();
    voices.reverse();
    assert_eq!(
        plans,
        compare_assignments(&roles, &voices, Lang::Zh, None, true, &edges)
    );
}

#[test]
fn dialogue_precedes_scene_and_locks_survive_missing_resources() {
    let mut roles = [1, 2, 3, 4].map(|id| role(id, 9, AgeGroup::Adult));
    roles[0].voice_id = Some("甲音".into());
    roles[1].voice_id = Some("乙音".into());
    roles[3].voice_id = Some("已撤销".into());
    let plans = compare_assignments(
        &roles,
        &[voice("甲音"), voice("乙音")],
        Lang::Zh,
        None,
        true,
        &[(1, 3, 1, 1), (2, 3, 0, 100)],
    );
    for plan in [plans.greedy, plans.local_swap] {
        assert_eq!(plan.roles[2].voice_id.as_deref(), Some("乙音"));
        assert_eq!((plan.adjacent_collisions, plan.scene_collisions), (0, 100));
        assert_eq!(plan.roles[3].voice_id.as_deref(), Some("已撤销"));
        assert!(plan.roles[3].locked);
        assert_eq!(plan.conflicts.len(), 2);
        assert!(
            plan.conflicts
                .iter()
                .any(|c| c.character_id == 4 && c.other_character_id.is_none())
        );
    }
}

#[test]
fn line_count_age_and_same_scene_timbre_affect_assignment() {
    let mut young = voice("少年");
    young.age = AgeGroup::Young;
    let mut bright = voice("明亮");
    bright.style = "明亮".into();
    let mut roles = [
        role(1, 1, AgeGroup::Young),
        role(2, 100, AgeGroup::Adult),
        role(3, 4, AgeGroup::Adult),
    ];
    roles[2].voice_id = Some("低沉".into());
    let plans = compare_assignments(
        &roles,
        &[voice("低沉"), voice("低沉二"), bright, young],
        Lang::Zh,
        None,
        true,
        &[(2, 3, 3, 4)],
    );
    for plan in [plans.greedy, plans.local_swap] {
        assert_eq!(plan.roles[0].character_id, 2);
        assert_eq!(plan.roles[0].voice_id.as_deref(), Some("明亮"));
        assert_eq!(plan.roles[2].voice_id.as_deref(), Some("少年"));
        assert!(plan.conflicts.is_empty());
    }
}

#[test]
fn custom_unknown_metadata_is_usable_but_language_engine_and_narrator_are_hard_limits() {
    let mut custom = voice("clone:自定义");
    custom.age = AgeGroup::Unknown;
    custom.gender = Gender::Unknown;
    let mut cloud = voice("云");
    cloud.engine = VoiceEngineKind::Volc;
    let mut english = voice("英文");
    english.languages = vec!["en".into()];
    let mut wrong = voice("女");
    wrong.gender = Gender::Female;
    let voices = [
        voice("旁白"),
        cloud,
        english,
        wrong,
        voice("volc:伪本地"),
        custom,
    ];
    let plans = compare_assignments(
        &[role(1, 5, AgeGroup::Adult)],
        &voices,
        Lang::Zh,
        Some("旁白"),
        true,
        &[],
    );
    assert_eq!(
        plans.local_swap.roles[0].voice_id.as_deref(),
        Some("clone:自定义")
    );
}

#[test]
fn three_leads_keep_distinct_voices_when_their_chapters_do_not_overlap() {
    let roles = [1, 2, 3].map(|id| role(id, 200 - id as u32, AgeGroup::Adult));
    let mut young = voice("青年");
    young.age = AgeGroup::Young;
    let mut custom = voice("自定义");
    custom.age = AgeGroup::Unknown;
    let voices = [voice("成年"), young, custom];
    let plans = compare_assignments(&roles, &voices, Lang::Zh, None, true, &[]);
    for plan in [plans.greedy, plans.local_swap] {
        let distinct: std::collections::HashSet<_> = plan
            .roles
            .iter()
            .filter_map(|r| r.voice_id.as_deref())
            .collect();
        assert_eq!(distinct.len(), 3);
        assert_eq!(plan.roles[0].voice_id.as_deref(), Some("成年"));
    }
    let scarce = compare_assignments(&roles, &voices[..1], Lang::Zh, None, true, &[]);
    assert!(scarce.local_swap.conflicts.is_empty(), "远场可以复用");
}

#[test]
fn large_english_cast_preserves_locked_pairs_and_collision_totals() {
    let mut roles: Vec<_> = (1..=64)
        .map(|i| role(i, 100 - i as u32, AgeGroup::Adult))
        .collect();
    roles[0].voice_id = Some("A".into());
    roles[1].voice_id = Some("A".into());
    let voices = ["A", "B", "C"].map(|id| AssignmentVoice {
        languages: vec!["en-US".into()],
        ..voice(id)
    });
    let edges: Vec<_> = (1..=64)
        .flat_map(|i| (i + 1..=64).map(move |j| (i, j, u32::from(j - i == 1), 1)))
        .collect();
    let plans = compare_assignments(&roles, &voices, Lang::En, None, true, &edges);
    let score =
        |p: &aw_casting::voice_assignment::Plan| (p.adjacent_collisions, p.scene_collisions);
    assert!(score(&plans.local_swap) <= score(&plans.greedy));
    for plan in [plans.greedy, plans.local_swap] {
        assert!(plan.roles.iter().all(|r| r.voice_id.is_some()));
        assert_eq!(plan.roles[0].voice_id.as_deref(), Some("A"));
        assert_eq!(plan.roles[1].voice_id.as_deref(), Some("A"));
        let mut totals = (0, 0);
        for &(i, j, t, s) in &edges {
            if plan.roles[i as usize - 1].voice_id == plan.roles[j as usize - 1].voice_id {
                totals.0 += u64::from(t);
                totals.1 += u64::from(s);
            }
        }
        assert_eq!(score(&plan), totals);
        assert_eq!(plan.conflicts.len() as u64, totals.1);
    }
}
