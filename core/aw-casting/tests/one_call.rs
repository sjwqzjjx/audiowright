// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 有全书档案时默认一次判定：什么时候一次就够，哪些句子要复核，什么时候退回两步，泛称怎么归。
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aw_casting::{CastingConfig, CastingEvent, CastingRunner, CastingScope, review, review_risks};
use aw_cloud::LlmError;
use aw_project::Project;
use common::reader::{Truth, is_at_once, is_settle, open_lines};
use common::{FakeLlm, book_from_text, events, wait_terminal};

const SMALL: CastingConfig = CastingConfig {
    batch_dialogue: 2,
    context_lines: 2,
};

fn book(dir: &Path, chapters: &[&str]) -> PathBuf {
    let text: String = chapters
        .iter()
        .enumerate()
        .map(|(i, c)| format!("第{0}章 第{0}章\n\n{1}\n\n", i + 1, c.replace('\n', "\n\n")))
        .collect();
    book_from_text(dir, &text)
}

fn cast(path: &Path, llm: Arc<FakeLlm>) -> CastingRunner {
    let (listener, rx) = events();
    let r = CastingRunner::start(path, CastingScope::Book, llm, "模型甲", listener, SMALL).unwrap();
    let evs = wait_terminal(&rx);
    assert!(
        matches!(evs.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{evs:?}"
    );
    r
}

fn asked(llm: &FakeLlm) -> Vec<String> {
    llm.requests().into_iter().map(|r| r.schema_name).collect()
}

/// 全书每句台词判给谁。
fn speakers(p: &Project) -> Vec<String> {
    p.casting_drafts()
        .unwrap()
        .into_iter()
        .map(|d| d.speaker_name.unwrap_or("未知".into()))
        .collect()
}

/// 两个人各提到三次以上，够进档案。
const PAIR: &str = "韩蒙说：“走。”\n江勤说：“好。”\n韩蒙看了看江勤。\n大家看着韩蒙和江勤。\n门开了，韩蒙拉住江勤。";

fn pair() -> Truth {
    Truth::people(&["韩蒙", "江勤"])
}

#[test]
fn known_people_take_one_request_per_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, PAIR, PAIR]);
    let llm = Arc::new(FakeLlm::reading(pair()));
    let _r = cast(&path, llm.clone());
    assert_eq!(asked(&llm), ["casting_lines"; 3]);
    let p = Project::open(&path).unwrap();
    assert_eq!(
        speakers(&p),
        ["韩蒙", "江勤", "韩蒙", "江勤", "韩蒙", "江勤"]
    );
}

#[test]
fn a_newcomer_is_registered_in_the_same_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(
        dir.path(),
        &[PAIR, "赵乙说：“我来。”\n韩蒙说：“坐。”\n赵乙说：“谢谢。”"],
    );
    let llm = Arc::new(FakeLlm::reading(pair()));
    let _r = cast(&path, llm.clone());
    assert_eq!(asked(&llm), ["casting_lines"; 3]);
    // 下一批认得上一批登记的人，不再当新人
    assert!(llm.requests()[2].user.contains(r#""name":"赵乙""#));
    let p = Project::open(&path).unwrap();
    assert_eq!(speakers(&p), ["韩蒙", "江勤", "赵乙", "韩蒙", "赵乙"]);
}

/// 一次判定的应答换成 `reply`，两步照常。
fn answering(reply: &'static str) -> Arc<FakeLlm> {
    let odd = move |req: &aw_cloud::LlmJsonRequest| match is_at_once(req) {
        true => Ok(reply.to_string()),
        false => FakeLlm::read_now(req),
    };
    Arc::new(FakeLlm::reading(pair()).with_fallback(Box::new(odd)))
}

#[test]
fn an_unusable_answer_falls_back_once_and_is_remembered() {
    // 引用了没登记的人；缺一句；多一句；同一句写了两次；不是要求的格式
    for reply in [
        r#"{"who":{"D1":"周丙","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
        r#"{"who":{"D1":"韩蒙"},"new":[],"doubt":[],"mood":[]}"#,
        r#"{"who":{"D1":"韩蒙","D2":"江勤","D3":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
        r#"{"who":{"D1":"韩蒙","D1":"江勤","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
        r#"{"lines":[]}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = book(dir.path(), &[PAIR, PAIR]);
        let llm = answering(reply);
        drop(cast(&path, llm.clone()));
        let round = ["casting_lines", "casting_roster", "casting_lines"];
        assert_eq!(asked(&llm), [round, round].concat(), "{reply}");
        let p = Project::open(&path).unwrap();
        assert_eq!(speakers(&p), ["韩蒙", "江勤", "韩蒙", "江勤"]);
        aw_casting::discard_casting(&p).unwrap();
        let again = answering(reply);
        let _r = cast(&path, again.clone());
        assert!(again.requests().is_empty(), "{:?}", asked(&again));
    }
}

/// 紧挨引号写明“某某说”的句子以原文为准，判反或拿不准都不必再问。
#[test]
fn a_named_speech_tag_overrules_the_model_without_asking_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, PAIR]);
    let llm = answering(r#"{"who":{"D1":"江勤","D2":"韩蒙"},"new":[],"doubt":[2],"mood":[]}"#);
    let _r = cast(&path, llm.clone());
    assert_eq!(asked(&llm), ["casting_lines"; 2]);
    assert!(llm.requests().iter().all(|r| r.quick));
    let p = Project::open(&path).unwrap();
    assert_eq!(speakers(&p), ["韩蒙", "江勤", "韩蒙", "江勤"]);
    assert!(review_risks(&p).unwrap().is_empty());
}

#[test]
fn mood_is_kept_and_a_broken_mood_does_not_spoil_the_speakers() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, PAIR]);
    let llm = answering(
        r#"{"who":{"D1":"韩蒙","D2":"江勤"},"new":[],"doubt":[],"mood":[{"d":1,"e":"angry","i":0.8},{"d":2,"e":"怪","i":0.8},{"d":9,"e":"sad","i":0.8}]}"#,
    );
    let _r = cast(&path, llm.clone());
    assert_eq!(asked(&llm).len(), 2);
    let drafts = Project::open(&path).unwrap().casting_drafts().unwrap();
    assert_eq!(drafts[0].emotion, aw_project::Emotion::Angry);
    assert_eq!(drafts[1].emotion, aw_project::Emotion::Neutral);
}

/// 第二章没有说话标签：第一句拿不准，第二句确定。
const UNTAGGED: &str = "韩蒙停下脚步。\n“谁？”\n江勤从门后走出来。\n“我。”";

/// 第二章一次判定答 `first`，复核答 `second`；返回（判定与把握，全部请求）。
fn settled(
    text: &str,
    first: &'static str,
    second: Result<&'static str, LlmError>,
) -> (Vec<(String, f32)>, Vec<aw_cloud::LlmJsonRequest>) {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, text]);
    let odd = move |req: &aw_cloud::LlmJsonRequest| match () {
        _ if is_settle(req) => second.clone().map(String::from),
        _ if is_at_once(req) && !req.user.contains("韩蒙拉住江勤") => Ok(first.into()),
        _ => FakeLlm::read_now(req),
    };
    let llm = Arc::new(FakeLlm::reading(pair()).with_fallback(Box::new(odd)));
    let _r = cast(&path, llm.clone());
    let rows = Project::open(&path).unwrap().casting_drafts().unwrap();
    let who = rows.into_iter().skip(2);
    let who = who.map(|d| (d.speaker_name.unwrap_or("未知".into()), d.confidence));
    (who.collect(), llm.requests().split_off(1))
}

#[test]
fn only_doubtful_lines_are_asked_again_with_thinking() {
    let first = r#"{"who":{"D1":"江勤","D2":"江勤"},"new":[],"doubt":[1],"mood":[]}"#;
    let (who, reqs) = settled(UNTAGGED, first, Ok(r#"{"who":{"D1":"韩蒙"},"doubt":[]}"#));
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].quick && !reqs[1].quick);
    assert_eq!(open_lines(&reqs[1]), [1]);
    assert!(reqs[1].user.contains("<?>") && reqs[1].user.contains("<江勤>"));
    assert_eq!(who[0].0, "韩蒙");
    assert!(who[0].1 >= 0.8 && who[0].1 < who[1].1, "{who:?}");
    assert_eq!(who[1].0, "江勤");
}

#[test]
fn an_inconclusive_second_look_leaves_the_line_for_review() {
    let first = r#"{"who":{"D1":"江勤","D2":"江勤"},"new":[],"doubt":[1],"mood":[]}"#;
    // 仍拿不准；说未知；名单外的人；不是要求的格式
    for (second, speaker) in [
        (r#"{"who":{"D1":"韩蒙"},"doubt":[1]}"#, "韩蒙"),
        (r#"{"who":{"D1":"未知"},"doubt":[]}"#, "江勤"),
        (r#"{"who":{"D1":"周丙"},"doubt":[]}"#, "江勤"),
        (r#"{"who":{"D2":"韩蒙"},"doubt":[]}"#, "江勤"),
        ("不是 JSON", "江勤"),
    ] {
        let (who, reqs) = settled(UNTAGGED, first, Ok(second));
        assert_eq!(reqs.len(), 2, "{second}");
        assert_eq!(who[0].0, speaker, "{second}");
        assert!(who[0].1 < 0.8, "{second} {who:?}");
        assert_eq!(who[1], ("江勤".into(), 0.9));
    }
}

#[test]
fn calling_your_own_name_is_checked_again() {
    let text = "两人停下脚步。\n“江勤，你先走。”\n门后没有动静。\n“好。”";
    let first = r#"{"who":{"D1":"江勤","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#;
    let (who, reqs) = settled(text, first, Ok(r#"{"who":{"D1":"韩蒙"},"doubt":[]}"#));
    assert_eq!(open_lines(&reqs[1]), [1]);
    assert_eq!(who[0].0, "韩蒙");
}

/// 只有第二章的一批，按 `reply` 回答；返回（两句判给谁和把握，问了几次）。
fn second_chapter(text: &str, reply: &'static str) -> (Vec<(String, f32)>, usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, text]);
    let first = "韩蒙拉住江勤";
    let odd =
        move |req: &aw_cloud::LlmJsonRequest| match is_at_once(req) && !req.user.contains(first) {
            true => {
                // “少年〔〕”换成名单里带编号的那一个
                let label = req
                    .user
                    .split('〔')
                    .nth(1)
                    .and_then(|t| t.split('〕').next());
                let label = format!("少年〔{}〕", label.unwrap_or_default());
                Ok(reply.replace("少年〔〕", &label))
            }
            false => FakeLlm::read_now(req),
        };
    let llm = Arc::new(FakeLlm::reading(pair()).with_fallback(Box::new(odd)));
    let _r = cast(&path, llm.clone());
    let p = Project::open(&path).unwrap();
    let rows = p.casting_drafts().unwrap().into_iter().skip(2);
    let who = rows.map(|d| (d.speaker_name.unwrap_or("未知".into()), d.confidence));
    (who.collect(), asked(&llm).len() - 1)
}

/// 照抄了文中的称呼却忘了登记：程序补上，复核一次，没结论就进审核。
#[test]
fn an_unregistered_name_copied_from_the_text_is_accepted_for_review() {
    let (who, asks) = second_chapter(
        "士兵喊道：“站住！”\n江勤停下来。“怎么了？”",
        r#"{"who":{"D1":"士兵","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
    );
    assert_eq!(asks, 2, "补登记的称呼复核一次");
    assert!(who[0].0.starts_with("士兵") && who[0].1 < 0.8, "{who:?}");
    assert_eq!(who[1], ("江勤".into(), 0.9));
}

#[test]
fn a_bare_unnamed_title_means_the_one_on_the_list() {
    let (who, asks) = second_chapter(
        "少年抬头。“让开。”\n江勤停下来。“怎么了？”",
        r#"{"who":{"D1":"少年","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
    );
    assert_eq!(asks, 2, "补登记的称呼复核一次");
    assert!(who[0].0.starts_with("少年〔"), "{who:?}");
}

#[test]
fn pronouns_and_two_people_under_one_title_go_to_two_steps() {
    let (who, asks) = second_chapter(
        "他们抬头。“让开。”\n江勤说：“怎么了？”",
        r#"{"who":{"D1":"他们","D2":"江勤"},"new":[],"doubt":[],"mood":[]}"#,
    );
    assert_eq!((asks, who[1].0.as_str()), (3, "江勤"));
    assert!(!who[0].0.starts_with("他们"), "{who:?}");
    let (_, asks) = second_chapter(
        "少年抬头。“让开。”\n另一个少年笑了。“怎么了？”",
        r#"{"who":{"D1":"少年〔〕","D2":"少年"},"new":[{"name":"少年","aliases":[],"gender":"male","age":"young","description":""}],"doubt":[],"mood":[]}"#,
    );
    assert_eq!(asks, 3, "两个少年分不开");
}

#[test]
fn an_unknown_line_gets_one_second_look_then_goes_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(
        dir.path(),
        &[PAIR, "天黑了。\n“谁在那里？”\n韩蒙说：“我。”"],
    );
    let llm = Arc::new(FakeLlm::reading(pair()));
    let _r = cast(&path, llm.clone());
    assert_eq!(asked(&llm), ["casting_lines"; 3]);
    let p = Project::open(&path).unwrap();
    assert_eq!(speakers(&p)[2..], ["未知", "韩蒙"]);
    assert!(!review_risks(&p).unwrap().is_empty(), "未知要进疑点");
}

const BOYS: &str = "少年说：“让开。”\n韩蒙说：“不。”\n少年说：“快走。”\n韩蒙说：“行。”";

#[test]
fn an_unnamed_speaker_is_numbered_on_the_spot_and_never_joined_across_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, BOYS, BOYS]);
    let llm = Arc::new(FakeLlm::reading(pair()));
    let _r = cast(&path, llm.clone());
    assert!(
        asked(&llm).iter().all(|s| s == "casting_lines"),
        "{:?}",
        asked(&llm)
    );
    let p = Project::open(&path).unwrap();
    let who = speakers(&p);
    let boys: Vec<&String> = who.iter().filter(|s| s.starts_with("少年〔")).collect();
    assert_eq!(boys.len(), 4, "{who:?}");
    assert_eq!(boys[0], boys[1], "同一场连着的两批是同一个少年");
    assert_ne!(boys[0], boys[2], "另一章的少年是另一个人");
    let shown = review(&p).unwrap();
    let boy = shown
        .characters
        .iter()
        .find(|c| c.display_name == "少年")
        .unwrap();
    assert_eq!(
        (boy.gender, boy.age),
        (aw_project::Gender::Male, aw_project::AgeGroup::Young)
    );
    // 没开口的泛称不进角色表
    assert!(shown.characters.iter().all(|c| c.line_count > 0));
}

#[test]
fn unnamed_speakers_replay_after_a_break() {
    let dir = tempfile::tempdir().unwrap();
    let path = book(dir.path(), &[PAIR, BOYS]);
    let reference = tempfile::tempdir().unwrap();
    let whole = book(reference.path(), &[PAIR, BOYS]);
    drop(cast(&whole, Arc::new(FakeLlm::reading(pair()))));
    let expected = speakers(&Project::open(&whole).unwrap());

    // 第 3 批（第 2 章的后一半）断线
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let broken = Arc::new(FakeLlm::reading(pair()).with_fallback(Box::new(move |req| {
        if calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 2 {
            return Err(LlmError::Network("断线".into()));
        }
        FakeLlm::read_now(req)
    })));
    let (listener, rx) = events();
    let r = CastingRunner::start(&path, CastingScope::Book, broken, "模型甲", listener, SMALL);
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::Paused { .. })
    ));
    drop(r);
    let llm = Arc::new(FakeLlm::reading(pair()));
    let (listener, rx) = events();
    let _r = CastingRunner::resume(&path, llm.clone(), "模型甲", listener, SMALL).unwrap();
    assert!(matches!(
        wait_terminal(&rx).last(),
        Some(CastingEvent::ReadyForReview { .. })
    ));
    assert_eq!(asked(&llm), ["casting_lines"], "只补断掉的那一批");
    assert_eq!(speakers(&Project::open(&path).unwrap()), expected);
}
