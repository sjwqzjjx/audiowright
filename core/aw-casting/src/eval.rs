// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 评测（设计 §3.7）：读 `scripts/fixtures/casting/` 的 20 段，走与 App 相同的流程
//! （引号规则定旁白/台词 → 规则线索 → 分批两步 LLM → 角色表），按 M0 口径统计台词说话人准确率。
//!
//! 严格别名（Ruling）：只认 gold 规范名与非代称别名，`EXCLUDED_ALIASES` 里的代词、亲属称谓、
//! 职务和描述短语不算对；不用模型自己给的别名做传递匹配。

use std::path::Path;

use aw_cloud::LlmEngine;
use aw_text::Lang;
use serde::Deserialize;

use crate::{
    Line, LineKind, Roster, StepError, cast_batch, make_batches, normalize_name, rule_hints,
};

/// 不算“名字”的 gold 别名。
pub const EXCLUDED_ALIASES: &[&str] = &[
    "I",
    "my dear",
    "his lady",
    "his wife",
    "her father",
    "her mother",
    "mamma",
    "the Count",
    "our strange visitor",
    "uncle",
    "the uncle",
    "Scrooge's nephew",
    "the nephew",
    "you little devil",
    "You young dog",
    "the man",
    "a terrible voice",
    "the elderly gentleman",
    "her husband",
    "one of these three",
    "the second of the three",
    "The last of the three",
    "the young lady",
    "the young man",
    "he of the shabby coat",
    "姓萧的",
    "老板",
    "妈",
    "阿姨",
    "爸",
    "叔叔",
    "班长",
    "舰长",
    "头儿",
    "舰载智能",
    "房东太太",
    "小道士",
    "徒弟",
    "师父",
    "老道士",
    "狐妖",
];

#[derive(Debug, Clone, Deserialize)]
pub struct GoldSegment {
    pub index: usize,
    pub kind: String,
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GoldCharacter {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Gold {
    pub segments: Vec<GoldSegment>,
    pub characters: Vec<GoldCharacter>,
}

#[derive(Debug, Clone)]
pub struct Fixture {
    pub id: String,
    pub lang: Lang,
    pub lines: Vec<Line>,
    pub gold: Gold,
}

/// 读目录里的 `*.txt` + `*.gold.json`，按文件名排序。
pub fn load_fixtures(dir: &Path) -> Result<Vec<Fixture>, String> {
    let mut txts: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("读不了评测目录 {}：{e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    txts.sort();
    txts.iter()
        .map(|p| {
            let id = p
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let text = std::fs::read_to_string(p).map_err(|e| format!("{id}：{e}"))?;
            let gold_path = p.with_extension("gold.json");
            let gold: Gold = serde_json::from_str(
                &std::fs::read_to_string(&gold_path).map_err(|e| format!("{id}：{e}"))?,
            )
            .map_err(|e| format!("{id} 的 gold 解析失败：{e}"))?;
            let lang = if id.starts_with("en") {
                Lang::En
            } else {
                Lang::Zh
            };
            let raw: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            Ok(Fixture {
                lines: rebuild_lines(&raw),
                id,
                lang,
                gold,
            })
        })
        .collect()
}

/// 夹具一行一个片段、丢了段落信息。按书写习惯重建段落（Ruling）：一行并入上一段 ⇔
/// 本行是旁白且首个字母小写，或上一行是以逗号冒号等结尾的旁白，或上一行是引号内以逗号结尾的台词。
pub fn rebuild_lines(raw: &[&str]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut para = 0u32;
    for (i, text) in raw.iter().enumerate() {
        let kind = if aw_text::split_quotes(text)
            .iter()
            .any(|(k, _)| *k == aw_text::SegmentKind::Dialogue)
        {
            LineKind::Dialogue
        } else {
            LineKind::Narration
        };
        if i > 0 && !joins_previous(&out[i - 1], kind, text) {
            para += 1;
        }
        out.push(Line {
            kind,
            para,
            text: text.to_string(),
            segment_ids: vec![i as i64],
        });
    }
    out
}

fn joins_previous(prev: &Line, kind: LineKind, text: &str) -> bool {
    let lowercase_start = text
        .chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(char::is_lowercase);
    let prev_text = prev.text.trim_end();
    match (prev.kind, kind) {
        (_, LineKind::Narration) if lowercase_start => true,
        (LineKind::Narration, _) => prev_text.ends_with([',', ';', ':', '，', '：', '、']),
        (LineKind::Dialogue, LineKind::Narration) => {
            let inner = prev_text.trim_end_matches(['”', '"', '’', '」', '\'']);
            inner.ends_with([',', '，'])
        }
        (LineKind::Dialogue, LineKind::Dialogue) => false,
    }
}

/// gold 里某个角色的严格名字集合（规范化后）：规范名 + 非代称别名。
pub fn strict_names(gold: &Gold, name: &str) -> Vec<String> {
    let mut out = vec![normalize_name(name)];
    if let Some(c) = gold.characters.iter().find(|c| c.name == name) {
        out.extend(
            c.aliases
                .iter()
                .filter(|a| !EXCLUDED_ALIASES.contains(&a.as_str()))
                .map(|a| normalize_name(a)),
        );
    }
    out
}

/// 评分口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scoring {
    /// 规范化后与 gold 规范名或非代称别名完全相同。
    Exact,
    /// 参考口径（不用于验收）：另认名字变体——英文按词包含（`Jo March` ⊇ `Jo`，
    /// 区分性别的称谓要对得上，`Mrs. Wilson` ≠ `Jabez Wilson`）；中文只认名字加称谓后缀
    /// （`史密斯` ~ `史密斯先生`）。必须只对应 gold 里唯一一个角色；代称别名仍不算。
    Variant,
}

/// 英文按词比较时可以忽略的称谓：不区分性别、不区分人（`Mr`/`Mrs`/`Miss`/`Lady` 这类保留）。
const NEUTRAL_HONORIFICS: &[&str] = &["dr", "doctor", "captain", "professor"];

/// 中文名字变体里多出来的部分只能是这些称谓（`史密斯` ~ `史密斯先生`）；
/// 多出亲属称谓、“的X”等说明是另一个人（`陆小鱼妈妈` ≠ `陆小鱼`）。
const ZH_TITLE_SUFFIXES: &[&str] = &[
    "先生", "女士", "小姐", "同学", "老师", "师傅", "大人", "公子", "姑娘", "医生", "大夫", "教授",
    "警官",
];

fn tokens(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(normalize_name)
        .filter(|t| !t.is_empty() && !NEUTRAL_HONORIFICS.contains(&t.as_str()))
        .collect()
}

fn variant_of(pred: &str, name: &str) -> bool {
    let (p, n) = (normalize_name(pred), normalize_name(name));
    if p.is_empty() || n.is_empty() {
        return false;
    }
    if p == n {
        return true;
    }
    if pred.is_ascii() && name.is_ascii() {
        // 按词比较：短的一方的词全部出现在长的一方里（区分性别的称谓也算词，必须对得上）
        let (pt, nt) = (tokens(pred), tokens(name));
        let (short, long) = if pt.len() <= nt.len() {
            (&pt, &nt)
        } else {
            (&nt, &pt)
        };
        return !short.is_empty() && short.iter().all(|t| long.contains(t));
    }
    let (short, long) = if p.chars().count() <= n.chars().count() {
        (&p, &n)
    } else {
        (&n, &p)
    };
    short.chars().count() >= 2
        && long
            .strip_prefix(short.as_str())
            .is_some_and(|rest| ZH_TITLE_SUFFIXES.contains(&rest))
}

/// 预测名对应的 gold 角色（Variant 口径下必须唯一）。
fn matched_character<'a>(gold: &'a Gold, pred: &str, scoring: Scoring) -> Option<&'a str> {
    let p = normalize_name(pred);
    let exact: Vec<&str> = gold
        .characters
        .iter()
        .filter(|c| strict_names(gold, &c.name).contains(&p))
        .map(|c| c.name.as_str())
        .collect();
    if let [one] = exact.as_slice() {
        return Some(one);
    }
    if scoring == Scoring::Exact || !exact.is_empty() {
        return None;
    }
    let variants: Vec<&str> = gold
        .characters
        .iter()
        .filter(|c| {
            std::iter::once(c.name.as_str())
                .chain(c.aliases.iter().map(String::as_str))
                .filter(|a| !EXCLUDED_ALIASES.contains(a))
                .any(|a| variant_of(pred, a))
        })
        .map(|c| c.name.as_str())
        .collect();
    match variants.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// (命中, 台词总数)。只算 gold 里的台词行。
pub fn score_with(fixture: &Fixture, predicted: &[Option<String>], scoring: Scoring) -> (u32, u32) {
    let mut hits = 0;
    let mut total = 0;
    for g in fixture
        .gold
        .segments
        .iter()
        .filter(|g| g.kind == "dialogue")
    {
        let Some(speaker) = &g.speaker else { continue };
        total += 1;
        if let Some(Some(p)) = predicted.get(g.index)
            && matched_character(&fixture.gold, p, scoring) == Some(speaker.as_str())
        {
            hits += 1;
        }
    }
    (hits, total)
}

/// 分组口径（验收用）的 (命中, 台词总数)：不看名字，只看分组。预测角色与 gold 角色一对一配对，
/// 取命中台词最多的配法；同一个人始终归到同一个角色就算对（无名角色叫 “the convict” 还是
/// “the man” 不影响），两个人混成一个角色、一个人拆成两个角色时，只有配上的那一组算对。
/// 听众听到的就是这个：同一个人一种声音，不同的人不同声音。
pub fn group_score(fixture: &Fixture, predicted: &[Option<String>]) -> (u32, u32) {
    let mut gold_names: Vec<&str> = Vec::new();
    let mut pred_names: Vec<String> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut total = 0;
    for g in fixture
        .gold
        .segments
        .iter()
        .filter(|g| g.kind == "dialogue")
    {
        let Some(speaker) = &g.speaker else { continue };
        total += 1;
        let Some(Some(p)) = predicted.get(g.index) else {
            continue;
        };
        let gi = index_of(&mut gold_names, speaker.as_str());
        let pi = index_of(&mut pred_names, normalize_name(p));
        pairs.push((pi, gi));
    }
    let mut counts = vec![vec![0u32; gold_names.len()]; pred_names.len()];
    for (pi, gi) in pairs {
        counts[pi][gi] += 1;
    }
    (best_assignment(&counts), total)
}

fn index_of<T: PartialEq>(items: &mut Vec<T>, item: T) -> usize {
    items.iter().position(|x| *x == item).unwrap_or_else(|| {
        items.push(item);
        items.len() - 1
    })
}

/// 一对一配对的最大命中数：按预测角色逐个处理，状态是已用掉的 gold 角色集合（每段角色很少）。
fn best_assignment(counts: &[Vec<u32>]) -> u32 {
    let golds = counts.first().map_or(0, Vec::len);
    if golds > 20 {
        // 不会出现；退回贪心，避免状态爆炸
        return counts
            .iter()
            .map(|row| row.iter().copied().max().unwrap_or(0))
            .sum();
    }
    let mut best = std::collections::HashMap::from([(0u32, 0u32)]);
    for row in counts {
        let mut next = best.clone();
        for (&mask, &value) in &best {
            for (gi, &c) in row.iter().enumerate() {
                if c > 0 && mask & (1 << gi) == 0 {
                    let key = mask | (1 << gi);
                    let v = value + c;
                    if next.get(&key).is_none_or(|&old| old < v) {
                        next.insert(key, v);
                    }
                }
            }
        }
        best = next;
    }
    best.values().copied().max().unwrap_or(0)
}

/// 全等口径的 (命中, 台词总数)。
pub fn score(fixture: &Fixture, predicted: &[Option<String>]) -> (u32, u32) {
    score_with(fixture, predicted, Scoring::Exact)
}

/// 只用规则（不调 LLM）的预测：候选名。
pub fn rules_only(f: &Fixture) -> Vec<Option<String>> {
    rule_hints(&f.lines, f.lang)
        .into_iter()
        .map(|h| h.and_then(|h| h.candidate))
        .collect()
}

/// 跑一段：与 App 相同的分批两步流程；返回每行的说话人（角色表规范名）。
pub async fn run_fixture(
    engine: &dyn LlmEngine,
    f: &Fixture,
) -> Result<Vec<Option<String>>, StepError> {
    let hints = rule_hints(&f.lines, f.lang);
    let mut roster = Roster::new(Vec::new());
    let mut out = vec![None; f.lines.len()];
    for b in make_batches(0, &f.lines, 40, 10) {
        let slice = &hints[b.start..b.start + b.lines.len()];
        let outcome = cast_batch(engine, f.lang, &b, slice, &mut roster).await?;
        for (i, cast) in outcome.lines.into_iter().enumerate() {
            out[b.start + i] = cast.and_then(|c| c.speaker);
        }
    }
    // 后面的批可能给前面的角色补了别名、合并了名字：统一换成最终规范名
    Ok(out
        .into_iter()
        .map(|s| s.map(|n| roster.resolve(&n).map_or(n, |e| e.name.clone())))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> Vec<Fixture> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixtures/casting");
        load_fixtures(&dir).unwrap()
    }

    /// 5 句台词：A A B B C（gold）。
    fn abc_fixture() -> Fixture {
        let seg = |i: usize, sp: &str| GoldSegment {
            index: i,
            kind: "dialogue".into(),
            speaker: Some(sp.into()),
        };
        let mut f = fixtures().into_iter().next().unwrap();
        f.gold = Gold {
            segments: vec![
                seg(0, "A"),
                seg(1, "A"),
                seg(2, "B"),
                seg(3, "B"),
                seg(4, "C"),
            ],
            characters: Vec::new(),
        };
        f
    }

    fn p(names: &[Option<&str>]) -> Vec<Option<String>> {
        names.iter().map(|n| n.map(String::from)).collect()
    }

    #[test]
    fn grouping_ignores_names() {
        let f = abc_fixture();
        // 名字全不一样，但分组完全对：满分
        let pred = p(&[
            Some("the convict"),
            Some("the convict"),
            Some("x"),
            Some("x"),
            Some("y"),
        ]);
        assert_eq!(group_score(&f, &pred), (5, 5));
    }

    #[test]
    fn grouping_merge_and_split_lose_lines() {
        let f = abc_fixture();
        // A、B 混成一个角色：只算多的一组（2 句），C 对：3/5
        let merged = p(&[Some("m"), Some("m"), Some("m"), Some("m"), Some("c")]);
        assert_eq!(group_score(&f, &merged), (3, 5));
        // A 拆成两个角色：只算其中一组
        let split = p(&[Some("a1"), Some("a2"), Some("b"), Some("b"), Some("c")]);
        assert_eq!(group_score(&f, &split), (4, 5));
        // 没判出说话人算错
        let missing = p(&[None, Some("a"), Some("b"), Some("b"), None]);
        assert_eq!(group_score(&f, &missing), (3, 5));
    }

    #[test]
    fn grouping_is_one_to_one_and_optimal() {
        let f = abc_fixture();
        // 贪心先把 x 配给 A（2 句）会让 y 无处可配；最优是 x→B、y→A … 这里验证一对一取最大
        let pred = p(&[Some("y"), Some("x"), Some("x"), Some("x"), Some("y")]);
        // x: A1 B2；y: A1 C1。最优：x→B(2)+y→A(1) 或 y→C(1) = 3
        assert_eq!(group_score(&f, &pred), (3, 5));
    }

    #[test]
    fn loads_twenty_fixtures_with_314_dialogue() {
        let all = fixtures();
        assert_eq!(all.len(), 20);
        let total: u32 = all.iter().map(|f| score(f, &[]).1).sum();
        assert_eq!(total, 314);
        for f in &all {
            assert_eq!(
                f.lines.len(),
                f.gold.segments.len(),
                "{} 行数与 gold 不一致",
                f.id
            );
        }
    }

    #[test]
    fn strict_names_excludes_pronouns() {
        let f = fixtures().into_iter().find(|f| f.id == "en-04").unwrap();
        let names = strict_names(&f.gold, "Dr. Watson");
        assert!(names.contains(&normalize_name("Watson")));
        assert!(!names.contains(&normalize_name("I")));
        let names = strict_names(&f.gold, "King of Bohemia");
        assert!(names.contains(&normalize_name("Count Von Kramm")));
        assert!(!names.contains(&normalize_name("the Count")));
    }

    #[test]
    fn paragraph_rebuild_en01() {
        let f = fixtures().into_iter().find(|f| f.id == "en-01").unwrap();
        let p: Vec<u32> = f.lines.iter().take(4).map(|l| l.para).collect();
        assert_eq!(p[0], p[1]);
        assert_eq!(p[1], p[2]);
        assert_ne!(p[2], p[3]);
    }

    #[test]
    fn score_counts_only_dialogue() {
        let f = fixtures().into_iter().find(|f| f.id == "en-01").unwrap();
        let mut pred: Vec<Option<String>> = vec![Some("Mrs. Bennet".into()); f.lines.len()];
        let (hits, total) = score(&f, &pred);
        assert_eq!(total, 16);
        let mrs = f
            .gold
            .segments
            .iter()
            .filter(|g| g.speaker.as_deref() == Some("Mrs. Bennet"))
            .count();
        assert_eq!(hits as usize, mrs);
        pred[0] = Some("his lady".into());
        assert_eq!(score(&f, &pred).0 as usize, mrs - 1, "代称不算对");
    }

    #[test]
    fn variant_scoring() {
        let all = fixtures();
        let f03 = all.iter().find(|f| f.id == "en-03").unwrap();
        let g = &f03.gold;
        assert_eq!(
            matched_character(g, "Jo March", Scoring::Variant),
            Some("Jo")
        );
        assert_eq!(matched_character(g, "Jo March", Scoring::Exact), None);
        let f09 = all.iter().find(|f| f.id == "en-09").unwrap();
        // “Jacques” 是 Defarge 的别名，全等优先；Jacques One 全等匹配自己
        assert_eq!(
            matched_character(&f09.gold, "Jacques One", Scoring::Variant),
            Some("Jacques One")
        );
        // 描述性称呼仍不算
        assert_eq!(
            matched_character(&f09.gold, "the elderly gentleman", Scoring::Variant),
            None
        );
        let z07 = all.iter().find(|f| f.id == "zh-07").unwrap();
        assert_eq!(
            matched_character(&z07.gold, "史密斯", Scoring::Variant),
            Some("Smith")
        );
        let f05 = all.iter().find(|f| f.id == "en-05").unwrap();
        assert_eq!(
            matched_character(&f05.gold, "Holmes", Scoring::Variant),
            Some("Sherlock Holmes")
        );
        let f01 = all.iter().find(|f| f.id == "en-01").unwrap();
        assert_eq!(
            matched_character(&f01.gold, "Bennet", Scoring::Variant),
            None,
            "两个 Bennet，不唯一"
        );
        let en08 = all.iter().find(|f| f.id == "en-08").unwrap();
        assert_eq!(
            matched_character(&en08.gold, "the man", Scoring::Variant),
            None
        );
        // 区分性别的称谓不能去掉：Mrs. Wilson 是另一个人
        assert_eq!(
            matched_character(&f05.gold, "Mrs. Wilson", Scoring::Variant),
            None
        );
        assert_eq!(
            matched_character(&f05.gold, "Wilson", Scoring::Variant),
            Some("Jabez Wilson")
        );
        assert_eq!(
            matched_character(&f09.gold, "Defarge", Scoring::Variant),
            Some("Monsieur Defarge")
        );
        // 中文：多出来的部分只能是称谓（先生、同学……），亲属称谓说明是另一个人
        let z05 = all.iter().find(|f| f.id == "zh-05").unwrap();
        assert_eq!(
            matched_character(&z05.gold, "陆小鱼妈妈", Scoring::Variant),
            None
        );
        assert_eq!(
            matched_character(&z05.gold, "陆小鱼的同桌", Scoring::Variant),
            None
        );
    }
}
