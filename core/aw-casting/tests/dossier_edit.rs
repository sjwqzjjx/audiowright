// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 用户修改角色档案：改名、合并、拆开、标记；任务期间先记下，应用或放弃后写进工程。
mod common;

use std::sync::Arc;

use aw_casting::{
    AssignContext, CastingConfig, CastingEvent, CastingRunner, CastingScope, PersonRename,
    ReviewDecision, apply_review, builtin_voices, discard_casting, dismiss_person_hint, dossier,
    mark_person, merge_people, rename_person, review, set_person_traits, settle_people,
    split_person,
};
use aw_project::{AgeGroup, Gender, Project};
use aw_text::Lang;
use common::reader::Truth;
use common::{FakeLlm, book_from_text, events, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 2,
    context_lines: 2,
};
const FALLBACK: &str = "qwen3:vivian";

const TEXT: &str = "第1章 一\n\n韩蒙说：“走。”\n\n韩蒙说：“快。”\n\n蒙哥说：“嗯。”\n\n\
    “蒙哥！”韩蒙回头。\n\n第2章 二\n\n蒙哥说：“坐。”\n\n蒙哥说：“喝茶。”\n\n顾山说：“好。”\n\n\
    第3章 三\n\n顾山说：“天黑了。”\n\n顾山说：“回吧。”\n\n大家看着顾山。\n";

fn setup(dir: &std::path::Path) -> Project {
    Project::open(&book_from_text(dir, TEXT)).unwrap()
}

fn truth(verdict: &'static str) -> Truth {
    Truth::people(&["韩蒙", "蒙哥", "顾山"]).link("韩蒙", "蒙哥", verdict)
}

fn cast(p: &Project, scope: CastingScope, truth: Truth) -> CastingRunner {
    let (listener, rx) = events();
    let llm = Arc::new(FakeLlm::reading(truth));
    let r = CastingRunner::start(p.path(), scope, llm, "模型甲", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    r
}

fn apply(p: &Project) {
    let ctx = AssignContext {
        lang: Lang::Zh,
        narrator_voice: Some(FALLBACK),
        local_only: false,
        catalog: builtin_voices(),
    };
    apply_review(p, &ReviewDecision::default(), &ctx).unwrap();
    settle_people(p, FALLBACK).unwrap();
}

fn id(p: &Project, name: &str) -> i64 {
    let view = dossier(p).unwrap();
    let found = view.people.iter().find(|x| x.name == name);
    found.unwrap_or_else(|| panic!("没有 {name}：{view:?}")).id
}

fn roles(p: &Project) -> Vec<String> {
    let all = p.characters().unwrap();
    let mut names: Vec<String> = all
        .into_iter()
        .filter(|c| !c.is_narrator)
        .map(|c| c.name)
        .collect();
    names.sort();
    names
}

fn speakers(p: &Project) -> Vec<String> {
    let shown = review(p).unwrap();
    shown.characters.into_iter().map(|c| c.name).collect()
}

#[test]
fn rename_during_review_shows_at_once_and_is_written_on_apply() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    let _r = cast(&p, CastingScope::Book, truth("same"));
    let han = id(&p, "韩蒙");
    for taken in ["顾山", "蒙哥"] {
        let got = rename_person(&p, id(&p, "顾山"), taken).unwrap();
        assert_eq!(
            matches!(got, PersonRename::Taken { .. }),
            taken == "蒙哥",
            "{taken}"
        );
    }
    assert!(rename_person(&p, han, " ").is_err());
    assert_eq!(
        rename_person(&p, han, "韩大人").unwrap(),
        PersonRename::Renamed
    );
    set_person_traits(&p, han, Gender::Male, AgeGroup::Adult).unwrap();
    assert!(speakers(&p).contains(&"韩大人".into()));
    apply(&p);
    assert_eq!(roles(&p), ["韩大人", "顾山"]);
    let c = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "韩大人")
        .unwrap();
    assert_eq!((c.gender, c.age), (Gender::Male, AgeGroup::Adult));
    assert!(c.aliases.contains(&"韩蒙".into()) && c.aliases.contains(&"蒙哥".into()));
}

#[test]
fn renaming_an_existing_role_waits_for_the_running_job_then_reaches_the_project() {
    for discard in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let p = setup(dir.path());
        drop(cast(&p, CastingScope::Book, truth("same")));
        apply(&p);
        let ch = p.chapters().unwrap()[0].id;
        let _r = cast(&p, CastingScope::Chapters(vec![ch]), truth("same"));
        rename_person(&p, id(&p, "韩蒙"), "韩大人").unwrap();
        assert_eq!(roles(&p), ["韩蒙", "顾山"], "任务没结束时不改工程");
        assert_eq!(speakers(&p)[0], "韩大人");
        if discard {
            discard_casting(&p).unwrap();
            settle_people(&p, FALLBACK).unwrap();
        } else {
            apply(&p);
        }
        assert_eq!(roles(&p), ["韩大人", "顾山"], "放弃任务也保留改名");
        assert_eq!(id(&p, "韩大人"), id(&p, "韩大人"));
    }
}

#[test]
fn split_lists_chapters_to_redo_and_is_never_merged_again() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("same")));
    let view = dossier(&p).unwrap();
    let han = view.people.iter().find(|x| x.name == "韩蒙").unwrap();
    assert_eq!(han.merged.len(), 1);
    assert!(han.aliases.contains(&"蒙哥".into()));
    let ch: Vec<i64> = p.chapters().unwrap().iter().map(|c| c.id).collect();
    let nick = han.merged[0].0;
    assert_eq!(split_person(&p, nick).unwrap(), ch[..2]);
    // 已判的台词不动，重选后才分开
    assert!(!speakers(&p).contains(&"蒙哥".into()));
    discard_casting(&p).unwrap();
    let _r = cast(&p, CastingScope::Book, truth("same"));
    assert!(speakers(&p).contains(&"蒙哥".into()));
    assert!(
        dossier(&p).unwrap().hints.is_empty(),
        "说过不是同一人就不再建议"
    );
    assert!(review(&p).unwrap().merge_suggestions.is_empty());
}

#[test]
fn merging_two_roles_moves_their_lines_and_undo_keeps_them_apart() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("different")));
    apply(&p);
    assert_eq!(roles(&p), ["蒙哥", "韩蒙", "顾山"]);
    let (from, into) = (id(&p, "蒙哥"), id(&p, "韩蒙"));
    assert_eq!(merge_people(&p, from, into, FALLBACK).unwrap(), 0);
    assert_eq!(roles(&p), ["韩蒙", "顾山"]);
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    assert_eq!(roles(&p), ["蒙哥", "韩蒙", "顾山"]);
    let _r = cast(&p, CastingScope::Book, truth("different"));
    assert!(speakers(&p).contains(&"蒙哥".into()), "撤销后不再并回");
}

#[test]
fn merge_during_a_job_is_applied_after_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("different")));
    apply(&p);
    let ch = p.chapters().unwrap()[2].id;
    let _r = cast(&p, CastingScope::Chapters(vec![ch]), truth("different"));
    merge_people(&p, id(&p, "蒙哥"), id(&p, "韩蒙"), FALLBACK).unwrap();
    assert_eq!(roles(&p).len(), 3);
    assert!(dossier(&p).unwrap().people.iter().all(|x| x.name != "蒙哥"));
    apply(&p);
    assert_eq!(roles(&p), ["韩蒙", "顾山"]);
}

#[test]
fn marked_as_not_a_person_keeps_old_lines_but_takes_no_new_ones() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("same")));
    let ch: Vec<i64> = p.chapters().unwrap().iter().map(|c| c.id).collect();
    let gu = id(&p, "顾山");
    assert_eq!(mark_person(&p, gu, true).unwrap(), ch[1..]);
    assert!(speakers(&p).contains(&"顾山".into()));
    discard_casting(&p).unwrap();
    let r = cast(&p, CastingScope::Book, truth("same"));
    assert!(!speakers(&p).contains(&"顾山".into()), "{:?}", speakers(&p));
    drop(r);
    discard_casting(&p).unwrap();
    assert!(mark_person(&p, gu, false).unwrap().is_empty());
    let _r = cast(&p, CastingScope::Book, truth("same"));
    assert!(speakers(&p).contains(&"顾山".into()));
}

#[test]
fn hints_can_be_accepted_or_refused_and_survive_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("disguise")));
    let hint = dossier(&p).unwrap().hints.remove(0);
    dismiss_person_hint(&p, hint.from, hint.into).unwrap();
    assert!(dossier(&p).unwrap().hints.is_empty());
    assert!(review(&p).unwrap().merge_suggestions.is_empty());
    assert!(p.reset_people().is_err(), "任务没结束不能重新整理");
    discard_casting(&p).unwrap();
    rename_person(&p, id(&p, "顾山"), "顾先生").unwrap();
    p.reset_people().unwrap();
    let llm = Arc::new(FakeLlm::reading(truth("disguise")));
    let (listener, rx) = events();
    let _r = CastingRunner::start(
        p.path(),
        CastingScope::Book,
        llm.clone(),
        "模型甲",
        listener,
        SMALL,
    )
    .unwrap();
    wait_terminal(&rx);
    assert!(!llm.dossier_requests().is_empty(), "重新整理会重新请求");
    let view = dossier(&p).unwrap();
    assert!(view.people.iter().any(|x| x.name == "顾先生"), "{view:?}");
    assert!(
        view.people.iter().all(|x| x.name != "顾山"),
        "用户改的名字保留"
    );
}

/// 工程角色及其台词数。
fn lines(p: &Project) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = p
        .characters()
        .unwrap()
        .into_iter()
        .filter(|c| !c.is_narrator)
        .map(|c| {
            let of = |s: &aw_project::SegmentInfo| s.character_id == Some(c.id);
            let n = ids(p)
                .iter()
                .map(|&ch| {
                    p.segments(ch, 0, 1000)
                        .unwrap()
                        .iter()
                        .filter(|s| of(s))
                        .count()
                })
                .sum();
            (c.name, n)
        })
        .collect();
    out.sort();
    out
}

fn ids(p: &Project) -> Vec<i64> {
    p.chapters().unwrap().iter().map(|c| c.id).collect()
}

#[test]
fn merge_then_split_during_a_job_leaves_the_role_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    let chapters = ids(&p);
    drop(cast(
        &p,
        CastingScope::Chapters(vec![chapters[0]]),
        truth("different"),
    ));
    apply(&p);
    let before = lines(&p);
    let role = |p: &Project| {
        let all = p.characters().unwrap();
        all.into_iter().find(|c| c.name == "韩蒙").map(|c| c.id)
    };
    let han = role(&p).unwrap();
    drop(cast(
        &p,
        CastingScope::Chapters(vec![chapters[2]]),
        truth("different"),
    ));
    // 任务期间先改了性别，再并走、拆开：改动还在，角色还是它自己
    set_person_traits(&p, id(&p, "韩蒙"), Gender::Female, AgeGroup::Elder).unwrap();
    let (from, into) = (id(&p, "韩蒙"), id(&p, "顾山"));
    merge_people(&p, from, into, FALLBACK).unwrap();
    assert!(!speakers(&p).contains(&"韩蒙".to_string()));
    split_person(&p, from).unwrap();
    apply(&p);
    assert_eq!(role(&p), Some(han));
    let han = p.characters().unwrap().into_iter().find(|c| c.id == han);
    let han = han.unwrap();
    assert_eq!((han.gender, han.age), (Gender::Female, AgeGroup::Elder));
    let after = lines(&p);
    for row in before.iter().filter(|r| r.0 != "顾山") {
        assert!(after.contains(row), "{before:?} → {after:?}");
    }
    assert!(after.contains(&("顾山".into(), 2)), "{after:?}");
}

#[test]
fn a_role_merged_into_a_new_person_takes_that_name_after_the_job() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    let chapters = ids(&p);
    drop(cast(
        &p,
        CastingScope::Chapters(vec![chapters[0]]),
        truth("different"),
    ));
    apply(&p);
    drop(cast(
        &p,
        CastingScope::Chapters(vec![chapters[2]]),
        truth("different"),
    ));
    merge_people(&p, id(&p, "韩蒙"), id(&p, "顾山"), FALLBACK).unwrap();
    assert!(
        roles(&p).contains(&"韩蒙".to_string()),
        "任务没结束不改工程"
    );
    apply(&p);
    assert_eq!(
        lines(&p),
        [("蒙哥".to_string(), 1), ("顾山".to_string(), 4)]
    );
}

#[test]
fn a_merge_in_the_library_holds_even_for_people_the_user_edited() {
    let dir = tempfile::tempdir().unwrap();
    let p = setup(dir.path());
    drop(cast(&p, CastingScope::Book, truth("different")));
    apply(&p);
    set_person_traits(&p, id(&p, "蒙哥"), Gender::Male, AgeGroup::Adult).unwrap();
    let role = |name: &str| {
        let all = p.characters().unwrap();
        all.into_iter().find(|c| c.name == name).unwrap().id
    };
    let merge = aw_project::VoiceSwitch::Merge {
        from: role("蒙哥"),
        into: role("韩蒙"),
    };
    let plan = p.preview_voice_switch(merge, FALLBACK).unwrap();
    p.accept_voice_switch_with(&plan, None, false).unwrap();
    settle_people(&p, FALLBACK).unwrap();
    drop(cast(&p, CastingScope::Book, truth("different")));
    apply(&p);
    assert_eq!(roles(&p), ["韩蒙", "顾山"]);
}
