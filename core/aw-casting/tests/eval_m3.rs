// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use aw_casting::{
    HintSource, Line, LineKind, Roster, cast_batch,
    eval::{
        Book, Fixture, Gold, GoldCharacter, GoldSegment,
        audit::{self, ReviewCase},
        load_fixtures, rules_only, score,
    },
    parse_roster, rule_hints,
};
use aw_text::Lang;
use common::{FakeLlm, lines_json, roster_json};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fixtures");
const SEED: u64 = 20261222;

#[derive(Deserialize)]
struct Corpus {
    development: Vec<String>,
    holdout: Vec<Story>,
}

#[derive(Deserialize)]
struct Story {
    id: String,
    chapters: usize,
    turns: usize,
    prefixes: Vec<String>,
    suffixes: Vec<String>,
    anonymous: String,
    alias: String,
    tag: String,
    line: String,
    narration: String,
}

// 原创压力夹具，按书取笛卡尔积。同姓、首次匿名、后续揭名、旧人回归、每章引入新人。
fn generate(story: &Story) -> Book {
    let lang = if story.id.starts_with("en") {
        Lang::En
    } else {
        Lang::Zh
    };
    let names: Vec<_> = story
        .prefixes
        .iter()
        .flat_map(|p| story.suffixes.iter().map(move |s| format!("{p}{s}")))
        .collect();
    let mut chapters = vec![];
    for ch in 0..story.chapters {
        let mut lines = vec![];
        let mut segments = vec![];
        let mut push = |para, kind, text, speaker: Option<String>| {
            lines.push(Line {
                para,
                kind,
                text,
                segment_ids: vec![],
                note: None,
            });
            segments.push(GoldSegment {
                index: segments.len(),
                kind: if speaker.is_some() {
                    "dialogue"
                } else {
                    "narration"
                }
                .into(),
                speaker,
            });
        };
        push(0, LineKind::Narration, story.narration.repeat(100), None);
        let width = names.len().div_ceil(story.chapters);
        let start = width * ch;
        let end = (start + width).min(names.len());
        for turn in 0..story.turns {
            let para = turn as u32 + 1;
            let id = if turn % 4 == 3 {
                ((turn - 3) * 7) % start.max(1)
            } else {
                start + (turn / 4 * 3 + turn % 4) % (end - start)
            };
            let name = &names[id];
            let display = match (id, ch, turn) {
                (0, 0, 0) => &story.anonymous,
                (0, 1, 3) => &story.alias,
                _ => name,
            };
            if turn % 7 != 6 {
                push(
                    para,
                    LineKind::Narration,
                    format!("{display}{}", story.tag),
                    None,
                );
            }
            if turn == story.turns - 1 {
                push(
                    para,
                    LineKind::Narration,
                    story.line.clone(),
                    Some(name.clone()),
                );
            } else {
                push(
                    para,
                    LineKind::Dialogue,
                    format!("“{} {}”", story.line, turn + 1),
                    Some(name.clone()),
                );
            }
        }
        let characters = names[..end]
            .iter()
            .enumerate()
            .map(|(i, name)| GoldCharacter {
                name: name.clone(),
                aliases: if i == 0 {
                    vec![story.alias.clone()]
                } else {
                    vec![]
                },
            })
            .collect();
        chapters.push(Fixture {
            id: format!("{}-{ch}", story.id),
            lang,
            lines,
            gold: Gold {
                characters,
                segments,
            },
        });
    }
    Book::from_chapters(story.id.clone(), chapters).unwrap()
}

fn fixture_set() -> Vec<(&'static str, Book)> {
    let corpus: Corpus =
        serde_json::from_str(include_str!("../../testdata/m3/books.json")).unwrap();
    let mut ids = HashSet::new();
    let mut books = vec![];
    for id in corpus.development {
        assert!(ids.insert(id.clone()));
        books.push((
            "dev",
            Book::load(&Path::new(ROOT).join("casting-long").join(id)).unwrap(),
        ));
    }
    for story in corpus.holdout {
        assert!(ids.insert(story.id.clone()));
        books.push(("holdout", generate(&story)));
    }
    books
}

#[tokio::test]
async fn book_metrics_and_known_candidate_recall() {
    for (split, book) in fixture_set() {
        let f = book.fixture();
        let pred = book.predict(None).await.unwrap();
        let metrics = book.metrics(&pred, 0.8);
        let mut roster = Roster::default();
        let mut covered = [0; 3];
        let mut eligible = 0;
        let mut visited = HashSet::new();
        for (start, batch, hints) in book.batches() {
            let lists = [8, 16, 80].map(|limit| audit::candidates(&roster, batch, hints, limit));
            for (i, line) in batch.lines.iter().enumerate() {
                if line.kind != LineKind::Dialogue {
                    continue;
                }
                assert!(visited.insert(start + i));
                let Some(name) = &f.gold.segments[start + i].speaker else {
                    continue;
                };
                if let Some(role) = roster.resolve(name) {
                    eligible += 1;
                    for (j, list) in lists.iter().enumerate() {
                        covered[j] += usize::from(list.contains(&role.name.as_str()));
                    }
                }
            }
            let mut names = vec![];
            for name in hints
                .iter()
                .flatten()
                .filter_map(|h| h.candidate.as_deref())
            {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            roster.merge_step1(parse_roster(&roster_json(&names)).unwrap());
        }
        assert_eq!(
            visited.len(),
            f.lines
                .iter()
                .filter(|l| l.kind == LineKind::Dialogue)
                .count()
        );
        let aliases = audit::alias_coverage(&f.gold, &roster);
        println!(
            "M3 book {split} {} names={:?} aliases={aliases:?} candidates={covered:?}/{eligible} rules={metrics:?}",
            f.id,
            score(f, &pred.speakers)
        );
        if split == "holdout" {
            assert_eq!(metrics.split_characters.1, 100);
            assert_eq!(metrics.group_hits.1, 600);
            assert!(metrics.batches >= 15 && metrics.chapter_errors.1 >= 40);
            assert!(eligible > 0 && covered[0] <= covered[1] && covered[1] <= covered[2]);
            assert!(metrics.quote_recall.0 < metrics.quote_recall.1);
            assert!(f.lines.iter().any(|l| l.text.chars().count() > 1200));
        }
    }
}

#[test]
fn alias_coverage_rejects_ambiguous_and_wrong_owner() {
    let gold = Gold {
        segments: vec![],
        characters: vec![
            GoldCharacter {
                name: "林青".into(),
                aliases: vec!["小青".into(), "阿林".into(), "小青".into()],
            },
            GoldCharacter {
                name: "林雨".into(),
                aliases: vec!["阿林".into(), "雨儿".into()],
            },
        ],
    };
    let mut entries = parse_roster(&roster_json(&["林青", "林雨"])).unwrap();
    entries[0].aliases = vec!["小青".into(), "雨儿".into()];
    assert_eq!(audit::alias_coverage(&gold, &Roster::new(entries)), (1, 2));
}

#[tokio::test]
async fn review_holdout_by_language_tag_and_cast_size() {
    for (split, book) in fixture_set() {
        let f = book.fixture();
        let pred = book.predict(None).await.unwrap();
        let mut buckets = BTreeMap::<bool, Vec<_>>::new();
        let mut explicit = HashSet::new();
        for (start, _, hints) in book.batches() {
            for (i, hint) in hints.iter().enumerate() {
                if matches!(
                    hint.as_ref().and_then(|h| h.source),
                    Some(HintSource::TagBefore | HintSource::TagAfter)
                ) {
                    explicit.insert(start + i);
                }
            }
        }
        let mut prev = None;
        for (turn, g) in f
            .gold
            .segments
            .iter()
            .filter(|g| g.speaker.is_some())
            .enumerate()
        {
            let hint = &pred.speakers[g.index];
            // 固定替身：无提名时沿用上一轮，周期性制造高分冲突和低分正确项。
            let who = if turn % 13 == 0 {
                prev
            } else {
                hint.clone().or(prev)
            };
            prev = who.clone();
            let confidence = if turn % 5 == 0 { 0.6 } else { 0.95 };
            let risk = if who.is_none() {
                3
            } else if hint.is_some() && hint != &who {
                2
            } else {
                u8::from(confidence < 0.8)
            };
            let wrong = who != g.speaker;
            buckets
                .entry(explicit.contains(&g.index))
                .or_default()
                .push(ReviewCase {
                    confidence: Some(confidence),
                    risk,
                    raw_error: wrong,
                    edited_error: wrong.then_some(false),
                    review_ms: 6000,
                });
        }
        for (tag, rows) in buckets {
            let result = audit::compare(&rows, SEED, rows.len().div_ceil(20), 300_000);
            println!(
                "M3 review {split} {} cast={} tag={tag} sample={}/{} threshold={:?} risk={:?}",
                f.id,
                f.gold.characters.len(),
                result.sample_errors,
                result.sample.len(),
                result.threshold,
                result.risk
            );
            assert_eq!(result.threshold.eligible + result.sample.len(), rows.len());
            assert_eq!(result.risk.raw_errors, result.threshold.raw_errors);
        }
    }
}

#[test]
fn sample_is_disjoint_and_feedback_cannot_change_rank() {
    let mut rows = vec![
        ReviewCase {
            confidence: None,
            risk: 0,
            raw_error: false,
            edited_error: None,
            review_ms: 10
        };
        21
    ];
    let held = audit::compare(&rows, SEED, 1, 20).sample[0];
    rows[held].risk = 255;
    let mut others = (0..rows.len()).filter(|i| *i != held);
    let high = others.next().unwrap();
    rows[high] = ReviewCase {
        confidence: Some(0.95),
        risk: 2,
        raw_error: true,
        edited_error: Some(false),
        review_ms: 10,
    };
    let low = others.next().unwrap();
    rows[low] = ReviewCase {
        confidence: Some(0.79),
        risk: 1,
        raw_error: false,
        edited_error: Some(true),
        review_ms: 10,
    };
    let a = audit::compare(&rows, SEED, 1, 10);
    assert_eq!(a.sample, [held]);
    assert_eq!(
        (
            a.threshold.found,
            a.threshold.false_alarms,
            a.threshold.applied_errors
        ),
        (0, 1, 2)
    );
    assert_eq!(
        (a.risk.found, a.risk.applied_errors, a.risk.elapsed_ms),
        (1, 0, 10)
    );
    assert_eq!(a.risk.edits_per_thousand(), Some(50.0));
    assert_eq!(audit::compare(&rows, SEED, 1, 9).risk.reviewed, 0);
    assert_eq!(audit::compare(&rows, SEED, 1, 100).risk.reviewed, 2);
    assert_eq!(
        audit::compare(&rows, SEED, 30, 100)
            .risk
            .edits_per_thousand(),
        None
    );
}

#[test]
fn paragraph_ablation_for_five_review_cases() {
    let fixtures = load_fixtures(&Path::new(ROOT).join("casting")).unwrap();
    for (id, focus) in [
        ("zh-07", &[5, 6, 7][..]),
        ("zh-05", &[13, 17][..]),
        ("zh-02", &[11, 13][..]),
        ("zh-10", &[14, 16][..]),
        ("en-02", &[19][..]),
    ] {
        let mut f = fixtures.iter().find(|f| f.id == id).unwrap().clone();
        let mut flat = f.clone();
        for (i, line) in flat.lines.iter_mut().enumerate() {
            line.para = i as u32;
        }
        let base = rules_only(&flat);
        let reconstructed = rules_only(&f);
        if id == "en-02" {
            let source =
                include_str!("../../testdata/pride-and-prejudice-ch1-3.txt").replace('\n', " ");
            let para = f.lines[17..=19]
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            assert!(source.contains(&para));
            f.lines[19].para = f.lines[17].para;
        }
        let corrected = rules_only(&f);
        let hits = |v: &[Option<String>]| {
            focus
                .iter()
                .filter(|&&i| {
                    assert!(f.gold.segments[i].speaker.is_some());
                    v[i] == f.gold.segments[i].speaker
                })
                .count()
        };
        println!(
            "M3 B {id} flat={:?} reconstructed={:?} paragraph={:?} focus={}/{}/{} of {}",
            score(&f, &base),
            score(&f, &reconstructed),
            score(&f, &corrected),
            hits(&base),
            hits(&reconstructed),
            hits(&corrected),
            focus.len()
        );
        if id == "en-02" {
            assert_eq!(corrected[19].as_deref(), Some("Kitty"));
        }
    }
}

#[tokio::test]
async fn stable_scene_full_recheck_and_forced_fallback() {
    use serde_json::json;
    let pair = ["林青", "沈安"];
    let script = pair.repeat(20);
    let mut lines = aw_casting::eval::rebuild_lines(&["“风停了吗？”", "“还没有。”"].repeat(60));
    for (i, l) in lines.iter_mut().enumerate() {
        l.segment_ids = vec![i as i64];
    }
    let batches = aw_casting::make_batches(1, &lines, 40, 10);
    assert_eq!(batches.len(), 3);
    let mut reference = vec![];
    for mode in ["full", "fast", "fallback"] {
        let mut roster = Roster::default();
        let mut actual = vec![];
        let mut calls = 0;
        let mut fallbacks = 0;
        for (i, batch) in batches.iter().enumerate() {
            if mode == "full" {
                roster = Roster::new(roster.entries().to_vec());
            }
            let mut replies = vec![];
            let fast = i > 0 && mode != "full";
            let fallback = i == 2 && mode == "fallback";
            if fast {
                let mut rows: Vec<_> = script
                    .iter()
                    .map(|s| json!({"s":s,"e":"neutral","i":0.5,"c":0.9}))
                    .collect();
                if fallback {
                    rows[0]["s"] = json!("[新角色]");
                }
                replies.push(Ok(json!({"lines":rows}).to_string()));
            }
            if !fast || fallback {
                replies.extend([Ok(roster_json(&pair)), Ok(lines_json(&script))]);
            }
            let llm = FakeLlm::scripted(replies);
            let hints = rule_hints(&batch.lines, Lang::Zh);
            let result = cast_batch(&llm, Lang::Zh, batch, &hints, &mut roster)
                .await
                .unwrap();
            let requests = llm.requests();
            calls += requests.len();
            fallbacks += usize::from(requests.len() == 3);
            actual.extend(result.lines);
        }
        if mode == "full" {
            reference = actual;
        } else {
            assert_eq!(actual, reference);
        }
        assert_eq!(
            calls,
            match mode {
                "fast" => 4,
                _ => 6,
            }
        );
        assert_eq!(fallbacks, usize::from(mode == "fallback"));
        println!(
            "M3 C {mode} requests={calls}/120 per_1000={:.2} fallback={fallbacks} equivalent=true",
            calls as f64 * 1000.0 / 120.0
        );
    }
}

#[test]
fn local_corrections_survive_reopen_recast_and_apply() {
    use aw_casting::{
        AssignContext, CastingConfig, CastingEvent, CastingRunner, CastingScope, ReviewDecision,
        apply_review, builtin_voices,
    };
    use aw_project::{Project, SegmentKind};
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_book(dir.path(), 3, 85);
    let project = Project::open(&path).unwrap();
    let narrator = project.characters().unwrap()[0].id;
    let mut locked = vec![];
    for chapter in project.chapters().unwrap() {
        let segments = project.segments(chapter.id, 0, 500).unwrap();
        let target = segments
            .iter()
            .filter(|s| s.kind == SegmentKind::Dialogue)
            .nth(40)
            .unwrap();
        project.set_segment_speaker(target.id, narrator).unwrap();
        locked.push(target.id);
    }
    assert_eq!(locked.len(), 3);
    drop(project);
    let llm = FakeLlm::scripted(vec![]).with_fallback(common::auto_responder(&["林舟"]));
    let (listener, rx) = common::events();
    let runner = CastingRunner::start(
        &path,
        CastingScope::Book,
        Arc::new(llm),
        "m3-offline",
        listener,
        CastingConfig::default(),
    )
    .unwrap();
    let events = common::wait_terminal(&rx);
    assert!(
        matches!(events.last(), Some(CastingEvent::ReadyForReview { .. })),
        "{events:?}"
    );
    drop(runner);
    let project = Project::open(&path).unwrap();
    let drafts = project.casting_drafts().unwrap();
    assert_eq!(drafts.len(), 252);
    assert!(drafts.iter().all(|d| !locked.contains(&d.segment_id)));
    let ctx = AssignContext {
        lang: Lang::Zh,
        narrator_voice: None,
        local_only: true,
        catalog: builtin_voices(),
    };
    apply_review(&project, &ReviewDecision::default(), &ctx).unwrap();
    drop(project);
    let project = Project::open(&path).unwrap();
    for id in locked {
        let segment = project.segment(id).unwrap();
        assert!(segment.speaker_locked);
        assert_eq!(segment.character_id, Some(narrator));
    }
    println!("M3 safety locked_overwritten=0/3 drafts=252/255");
}
