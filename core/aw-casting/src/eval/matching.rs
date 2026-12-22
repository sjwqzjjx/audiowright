// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 分组口径：预测角色与金标角色一对一配对，取命中最多的配法。

use super::Fixture;
use crate::normalize_name;

/// 分组口径（验收用）的 (命中, 台词总数)：不看名字，只看分组。预测角色与 gold 角色一对一配对，
/// 取命中台词最多的配法；同一个人始终归到同一个角色就算对（无名角色叫 “the convict” 还是
/// “the man” 不影响），两个人混成一个角色、一个人拆成两个角色时，只有配上的那一组算对。
/// 听众听到的就是这个：同一个人一种声音，不同的人不同声音。
pub fn group_score(fixture: &Fixture, predicted: &[Option<String>]) -> (u32, u32) {
    let g = grouping(fixture, predicted);
    (
        g.correct.iter().filter(|&&hit| hit).count() as u32,
        g.correct.len() as u32,
    )
}

pub(super) struct Grouping {
    // 顺序与有说话人标注的金标台词一致。边界和置信度分析必须沿用全书同一份匹配。
    pub(super) correct: Vec<bool>,
    pub(super) split: usize,
    pub(super) merged: usize,
    pub(super) golds: usize,
    pub(super) predictions: usize,
}

pub(super) fn grouping(fixture: &Fixture, predicted: &[Option<String>]) -> Grouping {
    let mut gold_names: Vec<&str> = Vec::new();
    let mut pred_names: Vec<String> = Vec::new();
    let mut pairs = Vec::new();
    for g in fixture
        .gold
        .segments
        .iter()
        .filter(|g| g.kind == "dialogue")
    {
        let Some(speaker) = &g.speaker else { continue };
        let gi = index_of(&mut gold_names, speaker.as_str());
        let pi = predicted
            .get(g.index)
            .and_then(Option::as_ref)
            .map(|p| index_of(&mut pred_names, normalize_name(p)));
        pairs.push(pi.map(|pi| (pi, gi)));
    }
    let (golds, predictions) = (gold_names.len(), pred_names.len());
    // 较小的一侧作行，每行只匹配一列，零权边表示没有命中。
    let orient = |(p, g)| if predictions <= golds { (p, g) } else { (g, p) };
    let mut counts = vec![vec![0u32; golds.max(predictions)]; golds.min(predictions)];
    let mut splits = vec![0; golds];
    let mut merges = vec![0; predictions];
    for &(p, g) in pairs.iter().flatten() {
        let (i, j) = orient((p, g));
        if counts[i][j] == 0 {
            splits[g] += 1;
            merges[p] += 1;
        }
        counts[i][j] += 1;
    }
    let columns = best_assignment(&counts);
    Grouping {
        correct: pairs
            .into_iter()
            .map(|pair| {
                pair.is_some_and(|pair| {
                    let (i, j) = orient(pair);
                    columns[i] == j
                })
            })
            .collect(),
        split: splits.into_iter().filter(|&n| n > 1).count(),
        merged: merges.into_iter().filter(|&n| n > 1).count(),
        golds,
        predictions,
    }
}

fn index_of<T: PartialEq>(items: &mut Vec<T>, item: T) -> usize {
    items.iter().position(|x| *x == item).unwrap_or_else(|| {
        items.push(item);
        items.len() - 1
    })
}

/// 矩形匈牙利算法，代价取命中数的相反数。行数 n ≤ 列数 m，时间 O(n²m)。
/// 内部从 1 编号，0 列是每轮增广的起点。相同代价按首次出现顺序打破平局。
fn best_assignment(counts: &[Vec<u32>]) -> Vec<usize> {
    let n = counts.len();
    let m = counts.first().map_or(0, Vec::len);
    let mut row_price = vec![0i64; n + 1];
    let mut col_price = vec![0i64; m + 1];
    let mut owner = vec![0; m + 1];
    let mut prev = vec![0; m + 1];
    for row in 1..=n {
        owner[0] = row;
        let mut col = 0;
        let mut used = vec![false; m + 1];
        let mut slack = vec![i64::MAX; m + 1];
        while owner[col] != 0 {
            used[col] = true;
            let i = owner[col];
            let (mut delta, mut next) = (i64::MAX, 0);
            for j in 1..=m {
                if used[j] {
                    continue;
                }
                let cost = -i64::from(counts[i - 1][j - 1]) - row_price[i] - col_price[j];
                if cost < slack[j] {
                    slack[j] = cost;
                    prev[j] = col;
                }
                if slack[j] < delta {
                    (delta, next) = (slack[j], j);
                }
            }
            for j in 0..=m {
                if used[j] {
                    row_price[owner[j]] += delta;
                    col_price[j] -= delta;
                } else {
                    slack[j] -= delta;
                }
            }
            col = next;
        }
        while col != 0 {
            owner[col] = owner[prev[col]];
            col = prev[col];
        }
    }
    let mut columns = vec![0; n];
    for (j, &row) in owner.iter().enumerate().skip(1) {
        if row != 0 {
            columns[row - 1] = j - 1;
        }
    }
    columns
}
