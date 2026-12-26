// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 全书角色档案：建档时的本机校验，以及单章、全书选角共用档案后的身份一致。
mod common;

use std::sync::Arc;

use aw_casting::{
    CastingConfig, CastingEvent, CastingRunner, CastingScope, dossier, review, review_risks,
};
use aw_cloud::LlmError;
use aw_project::Project;
use common::reader::{Truth, numbered};
use common::{FakeLlm, book_from_text, events, make_book, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 2,
    context_lines: 2,
};

/// 每章几段，前面自动加章名。
fn book(dir: &std::path::Path, chapters: &[&str]) -> std::path::PathBuf {
    let text: String = chapters
        .iter()
        .enumerate()
        .map(|(i, c)| format!("第{0}章 第{0}章\n\n{1}\n\n", i + 1, c.replace('\n', "\n\n")))
        .collect();
    book_from_text(dir, &text)
}

fn cast(
    path: &std::path::Path,
    scope: CastingScope,
    llm: Arc<FakeLlm>,
) -> (CastingRunner, Vec<CastingEvent>) {
    let (listener, rx) = events();
    let r = CastingRunner::start(path, scope, llm, "模型甲", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    (r, evs)
}

fn done(evs: &[CastingEvent]) {
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
}

/// 一章里每句台词判给谁。
fn speakers(p: &Project, chapter: i64) -> Vec<String> {
    p.casting_drafts_in(Some(chapter))
        .unwrap()
        .into_iter()
        .map(|d| d.speaker_name.unwrap_or("未知".into()))
        .collect()
}

fn ids(p: &Project) -> Vec<i64> {
    p.chapters().unwrap().iter().map(|c| c.id).collect()
}

/// 蒙哥就是韩蒙，第 2 章里两个叫法同时出现；第 3 章只用昵称。
const NICKNAME: &[&str] = &[
    "韩蒙说：“走。”\n韩蒙说：“快。”\n看见韩蒙，大家都让开。",
    "“蒙哥！”韩蒙回头。\n韩蒙说：“谁？”\n蒙哥说：“我在。”",
    "蒙哥说：“我来了。”\n蒙哥说：“坐吧。”\n少年说：“好。”",
    "少年说：“不好。”\n韩蒙说：“随你。”",
];

fn nickname() -> Truth {
    Truth::people(&["韩蒙", "蒙哥"]).link("韩蒙", "蒙哥", "same")
}

#[test]
fn one_chapter_knows_the_same_people_as_the_whole_book() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    let p = Project::open(&path).unwrap();
    let ch = ids(&p);
    let llm = Arc::new(FakeLlm::reading(nickname()));
    let (r, evs) = cast(&path, CastingScope::Chapters(vec![ch[2]]), llm.clone());
    done(&evs);
    assert!(
        evs.iter()
            .any(|e| matches!(e, CastingEvent::Dossier { .. }))
    );
    let single = p.casting_drafts_in(Some(ch[2])).unwrap();
    assert_eq!(speakers(&p, ch[2])[..2], ["韩蒙", "韩蒙"]);
    let asked = llm.dossier_requests().len();
    assert!(asked >= 2);
    drop(r);
    p.discard_casting().unwrap();
    let again = Arc::new(FakeLlm::reading(nickname()));
    let (_r, evs) = cast(&path, CastingScope::Book, again.clone());
    done(&evs);
    assert!(again.dossier_requests().is_empty(), "档案只建一次");
    assert_eq!(p.casting_drafts_in(Some(ch[2])).unwrap(), single);
    // 两章的“少年”是两个人
    let boys: Vec<String> = [
        speakers(&p, ch[2])[2].clone(),
        speakers(&p, ch[3])[0].clone(),
    ]
    .into();
    assert!(
        boys.iter().all(|b| b.starts_with("少年〔")) && boys[0] != boys[1],
        "{boys:?}"
    );
    let shown = review(&p).unwrap();
    assert!(!shown.characters.iter().any(|c| c.name == "蒙哥"));
}

#[test]
fn merging_needs_a_shared_passage_and_a_single_target() {
    // 小林没有和林舟同时出现过；阿玉可能是苏玉，也可能是陈玉
    let text = &[
        "林舟说：“走。”\n林舟说：“快。”\n小林说：“好。”\n林舟停下。",
        "小林说：“来。”\n小林说：“去。”\n苏玉说：“阿玉在。”\n陈玉说：“阿玉在。”",
        "苏玉说：“嗯。”\n陈玉说：“哦。”\n阿玉说：“诶。”\n阿玉说：“啊。”\n苏玉和陈玉都看着阿玉。",
        "黑狐说：“杀。”\n黑狐说：“撤。”\n顾山说：“黑狐是谁？”\n顾山说：“我不知道。”\n黑狐看着顾山。",
    ];
    let truth = Truth::people(&["林舟", "小林", "苏玉", "陈玉", "阿玉", "顾山"])
        .is("黑狐", ("person", "顾山", &[]))
        .is("小林", ("person", "林舟", &[]))
        .link("小林", "林舟", "same")
        .link("阿玉", "苏玉", "same")
        .link("阿玉", "陈玉", "same")
        .link("黑狐", "顾山", "disguise");
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), text);
    let (_r, evs) = cast(&path, CastingScope::Book, Arc::new(FakeLlm::reading(truth)));
    done(&evs);
    let p = Project::open(&path).unwrap();
    assert!(p.people().unwrap().iter().all(|x| x.merged_into.is_none()));
    let view = dossier(&p).unwrap();
    let hint = |a: &str, b: &str| {
        view.hints
            .iter()
            .find(|h| h.from_name == a && h.into_name == b)
            .map(|h| h.reason.clone())
    };
    assert!(hint("小林", "林舟").is_some(), "{:?}", view.hints);
    assert!(hint("阿玉", "苏玉").is_some() && hint("阿玉", "陈玉").is_some());
    assert!(hint("黑狐", "顾山").unwrap().contains("双重身份"));
    let ch = ids(&p);
    assert_eq!(speakers(&p, ch[3]), ["黑狐", "黑狐", "顾山", "顾山"]);
    let shown = review(&p).unwrap();
    let disguise = ("黑狐".to_string(), "顾山".to_string());
    assert!(shown.merge_suggestions.contains(&disguise));
    assert!(shown.doubtful_merges.contains(&disguise), "一键应用不带上");
}

#[test]
fn names_outside_the_book_and_shared_titles_are_dropped() {
    let truth = Truth::default()
        .is("陈伶", ("person", "书外真名", &["师父", "戏神", "陈导"]))
        .is("执法者", ("group", "执法者", &[]))
        .is("韩蒙", ("person", "韩蒙", &["执法者"]));
    let dir = tempfile::tempdir().unwrap();
    let path = book(
        dir.path(),
        &[
            "陈伶说：“走。”\n陈伶说：“我就是陈导。”\n师父说：“去吧，陈伶。”",
            "执法者说：“站住。”\n执法者说：“别动。”\n韩蒙说：“住手。”\n韩蒙说：“退下，执法者。”",
        ],
    );
    let (_r, evs) = cast(&path, CastingScope::Book, Arc::new(FakeLlm::reading(truth)));
    done(&evs);
    let p = Project::open(&path).unwrap();
    let view = dossier(&p).unwrap();
    let person = |n: &str| view.people.iter().find(|x| x.name == n);
    assert_eq!(person("陈伶").unwrap().aliases, ["陈导"]);
    assert!(person("韩蒙").unwrap().aliases.is_empty());
    assert!(person("执法者").is_none());
    // 档案判为一类人的词按场合处理
    let guard = &speakers(&p, ids(&p)[1])[0];
    assert!(guard.starts_with("执法者〔"), "{guard}");
}

/// 陈伶前两章只叫“少年”，第 3 章报名；第 4 章的少年是别人。
const REVEAL: &[&str] = &[
    "少年说：“好冷。”\n少年说：“有人吗？”",
    "少年说：“谁在那里？”\n老人说：“是我。”",
    "少年抬头，他叫陈伶。\n陈伶说：“我叫陈伶。”\n陈伶说：“你呢？”\n老人看着陈伶。\n大家都认识陈伶。",
    "少年说：“让开。”\n陈伶说：“不让。”",
];

#[test]
fn a_title_used_before_the_name_is_revealed_belongs_to_that_person_only_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), REVEAL);
    let p = Project::open(&path).unwrap();
    let ch = ids(&p);
    let truth = || Truth::people(&["陈伶"]).reveal("陈伶", &[1, 2]);
    let (r, evs) = cast(
        &path,
        CastingScope::Chapters(vec![ch[0]]),
        Arc::new(FakeLlm::reading(truth())),
    );
    done(&evs);
    let single = speakers(&p, ch[0]);
    assert_eq!(single, ["陈伶", "陈伶"]);
    drop(r);
    p.discard_casting().unwrap();
    let (_r, evs) = cast(
        &path,
        CastingScope::Book,
        Arc::new(FakeLlm::reading(truth())),
    );
    done(&evs);
    assert_eq!(speakers(&p, ch[0]), single);
    assert_eq!(speakers(&p, ch[1])[0], "陈伶");
    assert!(speakers(&p, ch[3])[0].starts_with("少年〔"));
    let doubts: Vec<_> = review_risks(&p)
        .unwrap()
        .into_iter()
        .filter(|r| r.reason.contains("按后文把本章的“少年”认作陈伶"))
        .map(|r| r.chapter_id)
        .collect();
    assert_eq!(doubts, [ch[0], ch[1]], "每章只在第一句提示");
    let risks = review_risks(&p).unwrap();
    assert!(
        !risks.iter().any(|r| r.reason.contains("说话标签冲突")),
        "{risks:?}"
    );
    let shown = review(&p).unwrap();
    let chen = shown.characters.iter().find(|c| c.name == "陈伶").unwrap();
    assert!(!chen.aliases.contains(&"少年".into()), "称呼不成为全书别名");
}

#[test]
fn english_books_share_people_across_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = book_from_text(
        dir.path(),
        "Chapter 1\n\nSherlock Holmes said, “Come in.”\n\nSherlock Holmes said, “Sit down.”\n\n\
         They looked at Sherlock Holmes in silence.\n\nWe followed Holmes, for Sherlock Holmes knew the way.\n\n\
         Chapter 2\n\nHolmes said, “I see.”\n\nHolmes said, “Indeed.”\n\nIt was late when Holmes left.\n\n\
         Chapter 3\n\nHolmes said, “Watson!”\n\nHolmes said, “Hurry.”\n\nI ran after Holmes.\n",
    );
    let truth =
        Truth::people(&["Sherlock Holmes", "Holmes"]).link("Holmes", "Sherlock Holmes", "same");
    let p = Project::open(&path).unwrap();
    let ch = ids(&p);
    let last = *ch.last().unwrap();
    let (_r, evs) = cast(
        &path,
        CastingScope::Chapters(vec![last]),
        Arc::new(FakeLlm::reading(truth)),
    );
    done(&evs);
    assert_eq!(speakers(&p, last), ["Sherlock Holmes", "Sherlock Holmes"]);
}

#[test]
fn interrupted_dossier_resumes_without_asking_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    let broken = Arc::new(FakeLlm::scripted(vec![]).with_dossier(Box::new(|req| {
        if req.schema_name == "dossier_people" {
            Ok(nickname().answer(req))
        } else {
            Err(LlmError::Network("断线".into()))
        }
    })));
    let (r, evs) = cast(&path, CastingScope::Book, broken.clone());
    let Some(CastingEvent::Paused { reason }) = evs.last() else {
        panic!("{evs:?}")
    };
    assert!(
        reason.contains("认识全书人物") && reason.contains("断线"),
        "{reason}"
    );
    assert!(broken.requests().is_empty(), "没认识完人不判台词");
    drop(r);
    let llm = Arc::new(FakeLlm::reading(nickname()));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    done(&wait_terminal(&rx));
    let names: Vec<_> = llm
        .dossier_requests()
        .into_iter()
        .map(|r| r.schema_name)
        .collect();
    assert!(!names.contains(&"dossier_people".to_string()), "{names:?}");
}

fn truncated<T>() -> Result<T, LlmError> {
    Err(LlmError::InvalidOutput(aw_cloud::TRUNCATED_MESSAGE.into()))
}

#[test]
fn one_hard_question_does_not_stop_the_book() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    // 只要这一批里有“蒙哥”，输出就被截断
    let hard = |req: &aw_cloud::LlmJsonRequest| numbered(&req.user).iter().any(|s| s == "蒙哥");
    let llm = Arc::new(
        FakeLlm::reading(nickname()).with_dossier(Box::new(move |req| {
            if req.schema_name == "dossier_people" && hard(req) {
                return truncated();
            }
            Ok(nickname().answer(req))
        })),
    );
    let (r, evs) = cast(&path, CastingScope::Book, llm.clone());
    done(&evs);
    let p = Project::open(&path).unwrap();
    let names: Vec<String> = p.people().unwrap().into_iter().map(|p| p.name).collect();
    assert!(names.contains(&"韩蒙".to_string()), "{names:?}");
    assert_eq!(speakers(&p, ids(&p)[0]), ["韩蒙", "韩蒙"]);
    // 截断的多项请求只发一次，单项两次
    let mut tries = std::collections::HashMap::new();
    for req in llm.dossier_requests() {
        if req.schema_name == "dossier_people" && hard(&req) {
            *tries.entry(numbered(&req.user).len()).or_insert(0) += 1;
        }
    }
    assert!(tries.len() > 1, "{tries:?}");
    assert!(
        tries.iter().all(|(&n, &t)| t == if n == 1 { 2 } else { 1 }),
        "{tries:?}"
    );
    drop(r);
}

#[test]
fn a_hard_pair_stays_unmerged_and_split_batches_are_not_resent() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    let broken = Arc::new(FakeLlm::scripted(vec![]).with_dossier(Box::new(|req| {
        match (req.schema_name.as_str(), numbered(&req.user).len()) {
            ("dossier_people", 2..) => truncated(),
            ("dossier_people", _) => Ok(nickname().answer(req)),
            _ => Err(LlmError::Network("断线".into())),
        }
    })));
    let (r, evs) = cast(&path, CastingScope::Book, broken);
    assert!(
        matches!(evs.last(), Some(CastingEvent::Paused { .. })),
        "{evs:?}"
    );
    drop(r);
    let llm = Arc::new(FakeLlm::reading(nickname()).with_dossier(Box::new(|req| {
        if req.schema_name == "dossier_links" {
            return truncated();
        }
        Ok(nickname().answer(req))
    })));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    done(&wait_terminal(&rx));
    assert!(
        llm.dossier_requests()
            .iter()
            .all(|r| r.schema_name != "dossier_people"),
        "拆开问过的直接用缓存"
    );
    let p = Project::open(&path).unwrap();
    assert!(p.people().unwrap().iter().all(|p| p.merged_into.is_none()));
}

#[test]
fn a_model_that_never_answers_pauses_early() {
    let dir = tempfile::tempdir().unwrap();
    let chapter = ["韩蒙", "江勤", "陈伶", "林舟", "苏晚", "赵乙"]
        .map(|n| format!("{n}说：“走。”\n{n}说：“快。”\n看见{n}，大家都让开。"))
        .join("\n");
    let path = book(dir.path(), &[&chapter, &chapter]);
    let llm = Arc::new(FakeLlm::scripted(vec![]).with_dossier(Box::new(|_| truncated())));
    let (_r, evs) = cast(&path, CastingScope::Book, llm.clone());
    let Some(CastingEvent::Paused { reason }) = evs.last() else {
        panic!("{evs:?}")
    };
    assert!(reason.contains("认识全书人物"), "{reason}");
    let sizes: Vec<usize> = llm
        .dossier_requests()
        .iter()
        .map(|r| numbered(&r.user).len())
        .collect();
    let singles = sizes.iter().filter(|&&n| n == 1).count();
    assert_eq!(singles, 6, "三个单项各试两次就停：{sizes:?}");
}

#[test]
fn changed_text_only_asks_about_new_people() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    let (r, evs) = cast(
        &path,
        CastingScope::Book,
        Arc::new(FakeLlm::reading(nickname())),
    );
    done(&evs);
    drop(r);
    let p = Project::open(&path).unwrap();
    p.discard_casting().unwrap();
    let ch = ids(&p);
    let first = p.segments(ch[0], 0, 100).unwrap();
    let plain = first.iter().find(|s| s.text_raw.contains("让开")).unwrap();
    p.update_segment_text(plain.id, "看见顾长风，大家围住顾长风，又放开顾长风。")
        .unwrap();
    let llm = Arc::new(FakeLlm::reading(nickname()));
    let (_r, evs) = cast(&path, CastingScope::Book, llm.clone());
    done(&evs);
    for req in llm.dossier_requests() {
        assert!(
            !numbered(&req.user).iter().any(|n| n == "韩蒙"),
            "{}",
            req.user
        );
    }
}

#[test]
fn very_short_books_skip_the_dossier() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_book(dir.path(), 1, 2);
    let llm = Arc::new(FakeLlm::reading(Truth::people(&["林舟", "苏晴"])));
    let (_r, evs) = cast(&path, CastingScope::Book, llm.clone());
    done(&evs);
    assert!(llm.dossier_requests().is_empty());
    assert!(
        !evs.iter()
            .any(|e| matches!(e, CastingEvent::Dossier { .. }))
    );
}

#[test]
fn switching_models_keeps_finished_chapters_and_the_dossier() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), NICKNAME);
    let p = Project::open(&path).unwrap();
    let ch = ids(&p);
    let first = Arc::new(
        FakeLlm::scripted(vec![])
            .with_fallback(Box::new(move |req| {
                // 第 3 章开始断线
                if req.user.contains("我来了") {
                    return Err(LlmError::Network("断线".into()));
                }
                FakeLlm::read_now(req)
            }))
            .with_dossier(Box::new(|req| Ok(nickname().answer(req)))),
    );
    let (r, evs) = cast(&path, CastingScope::Book, first);
    assert!(
        matches!(evs.last(), Some(CastingEvent::Paused { .. })),
        "{evs:?}"
    );
    drop(r);
    let before = [speakers(&p, ch[0]), speakers(&p, ch[1])];
    let other = Arc::new(FakeLlm::reading(nickname()));
    let (listener, rx) = events();
    let _r = CastingRunner::resume_with_engine(
        &path,
        other.clone(),
        "模型乙",
        listener,
        SMALL,
        Some(&CastingScope::Book),
    )
    .unwrap();
    done(&wait_terminal(&rx));
    assert!(other.dossier_requests().is_empty());
    assert!(!other.requests().iter().any(|r| r.user.contains("“快。”")));
    assert_eq!([speakers(&p, ch[0]), speakers(&p, ch[1])], before);
}

#[test]
fn people_the_dossier_kept_apart_are_never_merged_in_one_click() {
    let dir = tempfile::tempdir().unwrap();
    let text = "王明说：“走。”\n王明说：“快。”\n看见王明，大家让开。\n\
        王明远说：“坐。”\n王明远说：“好。”\n看见王明远，大家让开。";
    let path = book(dir.path(), &[text, text]);
    let llm = Arc::new(FakeLlm::reading(Truth::people(&["王明", "王明远"])));
    let (_r, evs) = cast(&path, CastingScope::Book, llm);
    done(&evs);
    let shown = review(&Project::open(&path).unwrap()).unwrap();
    let pair = ("王明".to_string(), "王明远".to_string());
    assert!(shown.merge_suggestions.contains(&pair), "{shown:?}");
    assert!(shown.doubtful_merges.contains(&pair), "{shown:?}");
}

#[test]
fn a_name_wrongly_filed_under_a_job_title_gets_its_own_person() {
    let dir = tempfile::tempdir().unwrap();
    let text = "江勤说：“走。”\n江勤说：“快。”\n执法者说：“站住。”\n江勤看着执法者。";
    let path = book(dir.path(), &[text, text]);
    let p = Project::open(&path).unwrap();
    let (gender, age) = (aw_project::Gender::Unknown, aw_project::AgeGroup::Unknown);
    // 改造前留下的错误：专名成了职务角色的别名
    let role = p.add_character("江勤", gender, age).unwrap();
    p.rename_character(role, "执法者").unwrap();
    let all = p.characters().unwrap();
    assert!(
        all.iter()
            .any(|c| c.name == "执法者" && c.aliases == ["江勤"])
    );
    let truth = Truth::people(&["江勤"]).is("执法者", ("group", "执法者", &[]));
    let (_r, evs) = cast(&path, CastingScope::Book, Arc::new(FakeLlm::reading(truth)));
    done(&evs);
    let people = p.people().unwrap();
    let jiang = people.iter().find(|p| p.name == "江勤").unwrap();
    assert_eq!(jiang.merged_into, None);
    let first = speakers(&p, ids(&p)[0]);
    assert_eq!(first[..2], ["江勤", "江勤"], "{first:?}");
}
