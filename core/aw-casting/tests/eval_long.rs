// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 只用金标和脚本引擎验证整书口径，不请求外部模型。

mod common;

use aw_casting::LineKind;
use aw_casting::eval::{
    Book, Fixture, Gold, GoldSegment, Predictions, group_score, load_fixtures, rules_only,
};
use aw_text::Lang;
use common::{FakeLlm, lines_json, roster_json};
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fixtures");

fn book(id: &str) -> Book {
    Book::load(&Path::new(ROOT).join("casting-long").join(id)).unwrap()
}

fn gold(f: &Fixture) -> Predictions {
    Predictions {
        speakers: f.gold.segments.iter().map(|s| s.speaker.clone()).collect(),
        confidence: f
            .gold
            .segments
            .iter()
            .map(|s| s.speaker.as_ref().map(|_| 0.9))
            .collect(),
    }
}

/// 每一项是（金标角色，预测角色，台词数）。允许两边角色数不同。
fn groups(pairs: &[(usize, usize, usize)]) -> (u32, u32) {
    let mut f = Fixture {
        id: "matrix".into(),
        lang: Lang::En,
        lines: vec![],
        gold: Gold {
            characters: vec![],
            segments: vec![],
        },
    };
    let mut pred = vec![];
    for &(gold, speaker, count) in pairs {
        for _ in 0..count {
            f.gold.segments.push(GoldSegment {
                index: pred.len(),
                kind: "dialogue".into(),
                speaker: Some(format!("C{gold}")),
            });
            pred.push(Some(format!("P{speaker}")));
        }
    }
    group_score(&f, &pred)
}

#[test]
fn large_cast_keeps_one_to_one_and_maximizes_global_hits() {
    let mut pairs: Vec<_> = (0..21).map(|i| (i, i, 1)).collect();
    pairs.push((0, 21, 3));
    assert_eq!(groups(&pairs), (23, 24));
    // 先取单格最大值 9 会错失 8 + 8。再加 80 个独立角色，覆盖两个矩形方向。
    let mut pairs = vec![(0, 0, 9), (0, 1, 8), (1, 0, 8), (2, 0, 1)];
    pairs.extend((3..83).map(|i| (i, i, 1)));
    assert_eq!(groups(&pairs), (96, 106));
    for (a, b, _) in &mut pairs {
        std::mem::swap(a, b);
    }
    assert_eq!(groups(&pairs), (96, 106));
    assert_eq!(groups(&[]), (0, 0));
}

#[test]
fn all_three_way_binary_matrices_match_exhaustive_search() {
    let permutations = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for mask in 0u32..512 {
        // 缺边、空行列、平局均需得到与穷举一致的总分。
        let weight = |i: usize, j: usize| (mask >> (i * 3 + j)) & 1;
        let pairs: Vec<_> = (0..9)
            .map(|k| (k / 3, k % 3, weight(k / 3, k % 3) as usize))
            .collect();
        let expected = permutations
            .iter()
            .map(|p| {
                p.iter()
                    .enumerate()
                    .map(|(i, &j)| weight(i, j))
                    .sum::<u32>()
            })
            .max()
            .unwrap();
        assert_eq!(groups(&pairs), (expected, mask.count_ones()), "mask={mask}");
    }
}

#[tokio::test]
async fn short_suite_is_unchanged_and_negated_quote_counts_as_false_positive() {
    let fixtures = load_fixtures(&Path::new(ROOT).join("casting")).unwrap();
    assert_eq!(fixtures.len(), 20);
    let mut total = 0;
    for f in fixtures {
        let expected = rules_only(&f);
        let book = Book::single(f);
        let pred = book.predict(None).await.unwrap();
        assert_eq!(pred.speakers, expected);
        let m = book.metrics(&pred, 0.8);
        assert_eq!(m.missed_errors, (0, 0));
        assert_eq!(m.false_alarms, (0, 0));
        total += m.group_hits.1;
        if book.fixture().id == "en-03" {
            assert_eq!(m.quote_precision, (14, 15));
            assert_eq!(m.quote_recall, (14, 14));
        }
    }
    assert_eq!(total, 314);
}

#[tokio::test]
async fn chapter_and_batch_share_roster_but_separate_runs_start_empty() {
    // 中文夹具里加引号的词按旁白处理；英文的“didn't say …”拿不准，仍当台词
    for (id, first, next, last, false_quotes) in [
        ("zh-tide", "林舟", "林遥", "守塔人", 0),
        ("en-signal", "Nora Bell", "Iris Bell", "the porter", 1),
    ] {
        let book = book(id);
        // 每批只报一个新名字。前两批只判给同一人，避免触发双人快速通道。
        // 第二批和第二章必须沿用上一批的角色，否则这些判定无法通过枚举校验。
        for _ in 0..2 {
            let llm = FakeLlm::scripted(vec![
                Ok(roster_json(&[first])),
                Ok(lines_json(&[first; 40])),
                Ok(roster_json(&[next])),
                Ok(lines_json(&[first; 6])),
                Ok(roster_json(&[last])),
                Ok(lines_json(&vec![next; 9 + false_quotes])),
            ]);
            let pred = book.predict(Some(&llm)).await.unwrap();
            let requests = llm.requests();
            assert_eq!(requests.len(), 6);
            assert!(!requests[1].schema_json.contains(last));
            assert!(requests[5].schema_json.contains(first));
            assert!(requests[5].schema_json.contains(next));
            assert_eq!(pred.speakers.last().unwrap().as_deref(), Some(next));
            assert_eq!(pred.confidence.last(), Some(&Some(0.9)));
            let m = book.metrics(&pred, 0.8);
            assert_eq!(m.batches, 3);
            assert_eq!(m.narration_assigned, (false_quotes, 8));
            assert_eq!(m.quote_precision, (55, 55 + false_quotes));
            assert_eq!(m.quote_recall, (55, 56));
            assert_eq!(m.missed_errors.1 + m.false_alarms.1, 55);
        }
    }
}

#[test]
fn newcomer_missed_on_debut_is_not_rescued_by_a_later_chapter() {
    for (id, newcomer) in [("zh-tide", "林遥"), ("en-signal", "Iris Bell")] {
        let book = book(id);
        let f = book.fixture();
        let mut pred = gold(f);
        let baseline = book.metrics(&pred, 0.8);
        assert_eq!(baseline.group_hits, (56, 56));
        assert_eq!(baseline.missed_newcomers, (0, 2));
        let turns: Vec<_> = f
            .gold
            .segments
            .iter()
            .filter(|s| s.speaker.is_some())
            .collect();
        // 第 41、43、45 句的新人全部错归给老角色，第二章才识别出来。
        for (turn, confidence) in [(40, Some(0.8)), (42, Some(0.79)), (44, None)] {
            let line = turns[turn].index;
            assert_eq!(turns[turn].speaker.as_deref(), Some(newcomer));
            pred.speakers[line].clone_from(&turns[39].speaker);
            pred.confidence[line] = confidence;
        }
        pred.confidence[turns[0].index] = Some(0.3);
        let m = book.metrics(&pred, 0.8);
        assert_eq!(m.group_hits, (53, 56));
        assert_eq!(m.missed_newcomers, (1, 2));
        assert_eq!(m.batch_errors, (3, 10));
        assert_eq!(m.chapter_errors, (2, 10));
        assert_eq!(m.merged_predictions, (1, 4));
        assert_eq!(m.split_characters, (1, 4));
        assert_eq!(m.missed_errors, (1, 2));
        assert_eq!(m.false_alarms, (1, 53));
    }
}

#[test]
fn chapter_identity_drift_loses_hits_even_if_each_chapter_is_internally_consistent() {
    let book = book("en-signal");
    let f = book.fixture();
    let mut pred = gold(f);
    let boundary = f
        .gold
        .segments
        .iter()
        .find(|g| g.kind == "narration" && f.lines[g.index].kind == LineKind::Dialogue)
        .unwrap()
        .index;
    for name in pred.speakers[boundary..].iter_mut().flatten() {
        if name == "Nora Bell" {
            *name = "Miles Reed".into();
        } else if name == "Miles Reed" {
            *name = "Nora Bell".into();
        }
    }
    let m = book.metrics(&pred, 0.8);
    assert_eq!(m.group_hits, (52, 56));
    assert_eq!(m.batch_errors, (0, 10));
    assert_eq!(m.chapter_errors, (2, 10));
    assert_eq!(m.missed_errors, (4, 4));
}

#[test]
fn reused_label_does_not_count_as_discovering_new_speaker() {
    let book = book("zh-tide");
    let f = book.fixture();
    let mut pred = gold(f);
    // 旧批已经用过 X，新人即使全被分到 X，最优分组只错一句，发现率仍应扣分。
    let old = f
        .gold
        .segments
        .iter()
        .find(|g| g.speaker.is_some())
        .unwrap();
    pred.speakers[old.index] = Some("X".into());
    for name in pred.speakers.iter_mut().flatten() {
        if name == "林遥" {
            *name = "x".into();
        }
    }
    let m = book.metrics(&pred, 0.8);
    assert_eq!(m.group_hits, (55, 56));
    assert_eq!(m.missed_newcomers, (1, 2));
}

#[test]
fn real_txt_import_keeps_quoted_words_in_narration_but_misses_unquoted_speech() {
    for (id, false_quotes) in [("zh-tide", 0), ("en-signal", 1)] {
        let chapters = load_fixtures(&Path::new(ROOT).join("casting-long").join(id)).unwrap();
        let mut f = chapters.into_iter().nth(1).unwrap();
        // 每一行对应一个独立原文段落。同段内有多个拆出的片段时，按原文行计一次。
        let text = f
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let dir = tempfile::tempdir().unwrap();
        let path = common::book_from_text(dir.path(), &text);
        let project = aw_project::Project::open(&path).unwrap();
        let chapter = project.chapters().unwrap()[0].id;
        let segments = project.segments(chapter, 0, 100).unwrap();
        let lines = aw_casting::lines_from_segments(&segments);
        let first = lines.first().unwrap().para;
        for line in &mut f.lines {
            line.kind = LineKind::Narration;
        }
        for line in lines.into_iter().filter(|l| l.kind == LineKind::Dialogue) {
            f.lines[(line.para - first) as usize].kind = LineKind::Dialogue;
        }
        let m = Book::single(f).metrics(&Predictions::default(), 0.8);
        assert_eq!(m.quote_precision, (9, 9 + false_quotes), "{id}");
        assert_eq!(m.quote_recall, (9, 10), "{id}");
    }
}
