// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 自动分配声音（设计 §3.5）。

use aw_casting::{
    AssignContext, VoiceEngineKind, VoiceInfo, assign_voices, assign_voices_with_relations,
    builtin_voices,
};
use aw_project::{AgeGroup, Gender, VoiceCandidate};
use aw_text::Lang;

fn c(id: i64, gender: Gender, age: AgeGroup, lines: u32) -> VoiceCandidate {
    VoiceCandidate {
        id,
        name: format!("角色{id}"),
        gender,
        age,
        line_count: lines,
        voice_id: None,
    }
}

fn ctx(lang: Lang, narrator: Option<&str>) -> AssignContext<'static> {
    AssignContext {
        lang,
        narrator_voice: narrator.map(|s| Box::leak(s.to_string().into_boxed_str()) as &str),
        local_only: false,
        catalog: builtin_voices(),
    }
}

fn voice_of(out: &[(i64, String)], id: i64) -> Option<&str> {
    out.iter().find(|(i, _)| *i == id).map(|(_, v)| v.as_str())
}

fn gender_of(v: &str) -> Gender {
    builtin_voices().iter().find(|x| x.id == v).unwrap().gender
}

#[test]
fn builtin_catalog_has_qwen_voices() {
    let v = builtin_voices();
    assert_eq!(v.len(), 9);
    assert!(
        v.iter()
            .all(|v| v.id.starts_with("qwen3:") && v.engine == VoiceEngineKind::Local)
    );
    assert!(
        v.iter()
            .any(|v| v.id == "qwen3:vivian" && v.gender == Gender::Female)
    );
}

#[test]
fn main_chars_get_distinct_voices() {
    let chars = [
        c(1, Gender::Male, AgeGroup::Young, 50),
        c(2, Gender::Female, AgeGroup::Young, 40),
        c(3, Gender::Male, AgeGroup::Elder, 30),
        c(4, Gender::Female, AgeGroup::Adult, 20),
    ];
    let out = assign_voices(&chars, &ctx(Lang::Zh, Some("qwen3:vivian")));
    assert_eq!(out.len(), 4);
    let voices: Vec<&str> = chars
        .iter()
        .map(|c| voice_of(&out, c.id).unwrap())
        .collect();
    let mut uniq = voices.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 4, "{voices:?}");
    assert!(!voices.contains(&"qwen3:vivian"), "不与旁白相同");
    for ch in &chars {
        assert_eq!(
            gender_of(voice_of(&out, ch.id).unwrap()),
            ch.gender,
            "{voices:?}"
        );
    }
    // 中文书的第一主角优先母语是中文的声音
    let first = builtin_voices().iter().find(|v| v.id == voices[0]).unwrap();
    assert_eq!(first.languages[0], "zh");
    // 老年男性角色拿到 Uncle Fu（年龄最接近）
    assert_eq!(voices[2], "qwen3:uncle_fu");
}

#[test]
fn minor_share_pool_by_gender() {
    let chars = [
        c(1, Gender::Male, AgeGroup::Young, 50),
        c(2, Gender::Male, AgeGroup::Adult, 2),
        c(3, Gender::Male, AgeGroup::Adult, 1),
        c(4, Gender::Female, AgeGroup::Adult, 1),
        c(5, Gender::Unknown, AgeGroup::Unknown, 1),
    ];
    let out = assign_voices(&chars, &ctx(Lang::Zh, None));
    let v2 = voice_of(&out, 2).unwrap();
    assert_eq!(voice_of(&out, 3), Some(v2), "次要男性共用一个路人声音");
    assert_ne!(voice_of(&out, 1), Some(v2), "主角不用路人声音");
    assert_eq!(gender_of(voice_of(&out, 4).unwrap()), Gender::Female);
    assert!(voice_of(&out, 5).is_some(), "性别未知的次要角色也有声音");
}

#[test]
fn narrator_voice_excluded_and_existing_avoided() {
    let mut chars = vec![
        c(1, Gender::Male, AgeGroup::Young, 10),
        c(2, Gender::Male, AgeGroup::Young, 9),
    ];
    chars.push(VoiceCandidate {
        voice_id: Some("qwen3:dylan".into()),
        ..c(3, Gender::Male, AgeGroup::Young, 30)
    });
    let out = assign_voices(&chars, &ctx(Lang::Zh, Some("qwen3:eric")));
    assert!(voice_of(&out, 3).is_none(), "已有声音的不动");
    for id in [1, 2] {
        let v = voice_of(&out, id).unwrap();
        assert_ne!(v, "qwen3:eric");
        assert_ne!(v, "qwen3:dylan");
    }
    assert_ne!(voice_of(&out, 1), voice_of(&out, 2));
}

#[test]
fn local_only_filters_volc() {
    static CATALOG: &[VoiceInfo] = &[
        VoiceInfo {
            id: "volc:a",
            engine: VoiceEngineKind::Volc,
            display_name: "A",
            gender: Gender::Male,
            age: AgeGroup::Young,
            languages: &["zh"],
            style: "x",
            supports_emotion: false,
        },
        VoiceInfo {
            id: "qwen3:b",
            engine: VoiceEngineKind::Local,
            display_name: "B",
            gender: Gender::Male,
            age: AgeGroup::Adult,
            languages: &["zh"],
            style: "y",
            supports_emotion: true,
        },
    ];
    let chars = [c(1, Gender::Male, AgeGroup::Young, 10)];
    let mut cx = ctx(Lang::Zh, None);
    cx.catalog = CATALOG;
    assert_eq!(voice_of(&assign_voices(&chars, &cx), 1), Some("volc:a"));
    cx.local_only = true;
    assert_eq!(voice_of(&assign_voices(&chars, &cx), 1), Some("qwen3:b"));
}

#[test]
fn more_mains_than_voices_fall_back() {
    let chars: Vec<_> = (1..=8)
        .map(|i| c(i, Gender::Female, AgeGroup::Young, 100 - i as u32))
        .collect();
    let out = assign_voices(&chars, &ctx(Lang::En, None));
    assert_eq!(out.len(), 8, "声音不够时也每人都有声音");
    let first4: Vec<_> = (1..=4).map(|i| voice_of(&out, i).unwrap()).collect();
    let mut u = first4.clone();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), first4.len(), "前几个主要角色互不相同");
}

#[test]
fn catalog_merges_volc_voices() {
    use aw_casting::{catalog_for, voice_catalog, volc_supports_emotion, volc_voices};
    let volc = volc_voices();
    assert!(volc.len() >= 6);
    assert!(
        volc.iter()
            .all(|v| v.id.starts_with("volc:") && v.engine == VoiceEngineKind::Volc)
    );
    for lang in ["zh", "en"] {
        for g in [Gender::Male, Gender::Female] {
            assert!(
                volc.iter()
                    .any(|v| v.languages.first() == Some(&lang) && v.gender == g),
                "缺 {lang} {g:?} 的火山音色"
            );
        }
    }
    let all = voice_catalog();
    assert_eq!(all.len(), builtin_voices().len() + volc.len());
    let mut ids: Vec<_> = all.iter().map(|v| v.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), all.len(), "声音 id 不能重复");
    assert_eq!(catalog_for(false).len(), all.len());
    let local = catalog_for(true);
    assert_eq!(local.len(), builtin_voices().len());
    assert!(local.iter().all(|v| v.engine == VoiceEngineKind::Local));
    assert!(volc_supports_emotion("volc:BV700_streaming"));
    assert!(!volc_supports_emotion("volc:BV001_streaming"));
    assert!(!volc_supports_emotion("qwen3:vivian"));
    assert!(!volc_supports_emotion("volc:nope"));
}

#[test]
fn local_only_never_assigns_volc_even_when_voices_run_out() {
    let chars: Vec<_> = (1..=12)
        .map(|i| {
            c(
                i,
                Gender::Male,
                AgeGroup::Adult,
                if i <= 8 { 50 } else { 1 },
            )
        })
        .chain((13..=16).map(|i| c(i, Gender::Unknown, AgeGroup::Unknown, 1)))
        .collect();
    let mut cx = ctx(Lang::Zh, Some("qwen3:vivian"));
    cx.catalog = aw_casting::voice_catalog();
    cx.local_only = true;
    let out = assign_voices(&chars, &cx);
    assert_eq!(out.len(), chars.len());
    assert!(out.iter().all(|(_, v)| v.starts_with("qwen3:")), "{out:?}");
    cx.local_only = false;
    let out = assign_voices(&chars, &cx);
    assert!(
        out.iter().any(|(_, v)| v.starts_with("volc:")),
        "关掉只用本机时可以分到火山音色"
    );
}

fn v(id: &'static str, engine: VoiceEngineKind, gender: Gender) -> VoiceInfo {
    VoiceInfo {
        id,
        engine,
        display_name: id,
        gender,
        age: AgeGroup::Adult,
        languages: &["zh"],
        style: "平和",
        supports_emotion: true,
    }
}

#[test]
fn minor_fallback_respects_local_only() {
    // 本机只有一个女声（给旁白）和一个男声；云端还有女声。只用本机时次要女角色不能分到云端声音。
    let catalog: &'static [VoiceInfo] = Box::leak(Box::new([
        v("local:f", VoiceEngineKind::Local, Gender::Female),
        v("local:m", VoiceEngineKind::Local, Gender::Male),
        v("volc:f", VoiceEngineKind::Volc, Gender::Female),
    ]));
    let ctx = AssignContext {
        lang: Lang::Zh,
        narrator_voice: Some("local:f"),
        local_only: true,
        catalog,
    };
    let out = assign_voices(&[c(1, Gender::Female, AgeGroup::Young, 1)], &ctx);
    assert_ne!(voice_of(&out, 1), Some("volc:f"), "{out:?}");
}

#[test]
fn minor_prefers_same_gender_assigned_over_other_pool() {
    // 男声只够主角用；次要男角色应共用主角的男声，而不是用路人女声。
    let catalog: &'static [VoiceInfo] = Box::leak(Box::new([
        v("local:m", VoiceEngineKind::Local, Gender::Male),
        v("local:f1", VoiceEngineKind::Local, Gender::Female),
        v("local:f2", VoiceEngineKind::Local, Gender::Female),
        v("local:f3", VoiceEngineKind::Local, Gender::Female),
    ]));
    let ctx = AssignContext {
        lang: Lang::Zh,
        narrator_voice: None,
        local_only: false,
        catalog,
    };
    let chars = [
        c(1, Gender::Male, AgeGroup::Young, 50),
        c(2, Gender::Male, AgeGroup::Young, 1),
        c(3, Gender::Female, AgeGroup::Young, 1),
    ];
    let out = assign_voices(&chars, &ctx);
    assert_eq!(voice_of(&out, 2), Some("local:m"), "{out:?}");
}

#[test]
fn adjacent_turns_outweigh_scene_frequency_and_existing_voices_stay_fixed() {
    let catalog = [
        v("a", VoiceEngineKind::Local, Gender::Female),
        v("b", VoiceEngineKind::Local, Gender::Female),
    ];
    let cx = AssignContext {
        catalog: &catalog,
        ..ctx(Lang::Zh, None)
    };
    let mut chars: Vec<_> = (1..=3)
        .map(|id| c(id, Gender::Female, AgeGroup::Adult, 1))
        .collect();
    chars[0].voice_id = Some("a".into());
    chars[1].voice_id = Some("b".into());
    // 两种音色都有主人，新角色需要复用。宁可与同场的乙共用，也要避开对话的甲。
    let out = assign_voices_with_relations(&chars, &cx, &[(1, 3, 1, 1), (2, 3, 0, 100)]);
    assert_eq!(out, [(3, "b".into())]);
    let out = assign_voices_with_relations(&chars, &cx, &[(1, 3, 2, 2), (2, 3, 3, 3)]);
    assert_eq!(out, [(3, "a".into())]);
}

#[test]
fn collision_does_not_justify_an_unsuitable_voice() {
    let local = |id| v(id, VoiceEngineKind::Local, Gender::Male);
    let catalog = [
        VoiceInfo {
            age: AgeGroup::Elder,
            ..local("elder")
        },
        VoiceInfo {
            languages: &["en"],
            ..local("en")
        },
        local("narrator"),
        v("cloud", VoiceEngineKind::Volc, Gender::Male),
        v("female", VoiceEngineKind::Local, Gender::Female),
        VoiceInfo {
            age: AgeGroup::Young,
            ..local("young")
        },
    ];
    let cx = AssignContext {
        catalog: &catalog,
        narrator_voice: Some("narrator"),
        local_only: true,
        lang: Lang::Zh,
    };
    let chars = [
        c(1, Gender::Male, AgeGroup::Young, 1),
        c(2, Gender::Male, AgeGroup::Young, 1),
    ];
    let out = assign_voices_with_relations(&chars, &cx, &[(1, 2, 9, 9)]);
    assert_eq!(out, [(1, "young".into()), (2, "young".into())]);
}

#[test]
fn two_voices_can_alternate_even_when_changing_one_role_only_moves_the_conflict() {
    let catalog = [
        v("a", VoiceEngineKind::Local, Gender::Male),
        v("b", VoiceEngineKind::Local, Gender::Male),
    ];
    let cx = AssignContext {
        catalog: &catalog,
        ..ctx(Lang::Zh, None)
    };
    let chars: Vec<_> = (1..=4)
        .map(|id| c(id, Gender::Male, AgeGroup::Adult, 1))
        .collect();
    // 先处理两端后会得到 a b b a，单独改中间任何一人都无法减少撞音。
    let turns = [(4, 1, 1, 1), (1, 2, 1, 1), (2, 3, 1, 1)];
    let out = assign_voices_with_relations(&chars, &cx, &turns);
    for (a, b, _, _) in turns {
        assert_ne!(voice_of(&out, a), voice_of(&out, b), "{out:?}");
    }
}

#[test]
fn cooccurrence_separates_minor_roles_and_is_stable_across_input_order() {
    let cx = ctx(Lang::Zh, Some("qwen3:vivian"));
    let mut chars: Vec<_> = (1..=4)
        .map(|id| c(id, Gender::Female, AgeGroup::Young, 2))
        .collect();
    let mut relations = [(1, 2, 1, 1), (1, 3, 0, 1), (2, 3, 1, 1)];
    let baseline = assign_voices(&chars, &cx);
    assert_eq!(baseline, assign_voices_with_relations(&chars, &cx, &[]));
    let out = assign_voices_with_relations(&chars, &cx, &relations);
    assert_ne!(voice_of(&out, 1), voice_of(&out, 2));
    assert_ne!(voice_of(&out, 2), voice_of(&out, 3));
    assert_ne!(voice_of(&out, 1), voice_of(&out, 3));
    assert_eq!(voice_of(&out, 4), voice_of(&baseline, 4));
    chars.reverse();
    relations.reverse();
    assert_eq!(out, assign_voices_with_relations(&chars, &cx, &relations));
}

/// 设计 §11-8：本机 CustomVoice 都支持情绪；火山只有多情感音色支持。
#[test]
fn catalog_marks_emotion_support() {
    use aw_casting::{builtin_voices, volc_supports_emotion, volc_voices};
    assert!(builtin_voices().iter().all(|v| v.supports_emotion));
    for v in volc_voices() {
        assert_eq!(v.supports_emotion, volc_supports_emotion(v.id), "{}", v.id);
    }
    assert!(volc_voices().iter().any(|v| v.supports_emotion));
    assert!(volc_voices().iter().any(|v| !v.supports_emotion));
}
