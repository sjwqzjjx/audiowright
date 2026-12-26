// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 长篇评测：全书统一行号与角色表，按章建批，统计批界、章界、新角色与置信度等指标。

use std::collections::HashMap;
use std::path::Path;

use aw_cloud::LlmEngine;

use super::matching::grouping;
use super::{Fixture, Gold, load_fixtures};
use crate::{
    Batch, LineKind, Roster, RosterEntry, RuleHint, StepError, cast_prepared, make_batches,
    normalize_name, prepare_batch, rule_hints,
};

/// 跑一段：复用 App 的分批和选角逻辑，返回每行的说话人（角色表规范名）。
pub async fn run_fixture(
    engine: &dyn LlmEngine,
    f: &Fixture,
) -> Result<Vec<Option<String>>, StepError> {
    Ok(Book::single(f.clone())
        .predict(Some(engine))
        .await?
        .speakers)
}

/// 章内建批与取规则线索，书内统一行号、角色表和评分映射。金标不参与推理。
pub struct Book {
    fixture: Fixture,
    hints: Vec<Option<RuleHint>>,
    chapter_starts: Vec<usize>,
    // 全书起始行和原始章内批次。保留章内 start、no 和前文。
    batches: Vec<(usize, Batch)>,
    /// 与 `batches` 一一对应的只读后文，和正式选角同一个函数生成。
    following: Vec<String>,
}

/// 行号与整本书的 fixture 对齐。纯规则、未识别引号等没有置信度，不能当成低置信度。
#[derive(Debug, Default)]
pub struct Predictions {
    pub speakers: Vec<Option<String>>,
    pub confidence: Vec<Option<f32>>,
}

impl Book {
    pub fn single(fixture: Fixture) -> Self {
        Self::prepare(fixture, vec![0])
    }

    fn prepare(fixture: Fixture, chapter_starts: Vec<usize>) -> Self {
        let mut hints = Vec::with_capacity(fixture.lines.len());
        let mut batches = vec![];
        let mut following = vec![];
        for (chapter_id, &offset) in chapter_starts.iter().enumerate() {
            let end = chapter_starts
                .get(chapter_id + 1)
                .copied()
                .unwrap_or(fixture.lines.len());
            let lines = &fixture.lines[offset..end];
            let mut chapter_hints = rule_hints(lines, fixture.lang);
            for mut b in make_batches(chapter_id as i64, lines, 40, 10) {
                // 评测夹具没有锁定句；后文与线索清理走正式选角的同一个预处理。
                following.push(prepare_batch(
                    &mut b,
                    lines,
                    &[],
                    fixture.lang,
                    &mut chapter_hints,
                    &|_| None,
                ));
                batches.push((offset + b.start, b));
            }
            hints.extend(chapter_hints);
        }
        Self {
            fixture,
            hints,
            chapter_starts,
            batches,
            following,
        }
    }

    /// 一个目录代表一本书，章节文件按文件名排序。各章金标须沿用同一规范名。
    pub fn load(dir: &Path) -> Result<Self, String> {
        let chapters = load_fixtures(dir)?;
        if chapters.is_empty() {
            return Err(format!("{} 没有章节", dir.display()));
        }
        let id = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self::from_chapters(id, chapters)
    }

    /// 离线生成的长篇夹具与文件夹使用同一套章内校验、偏移和全书匹配。
    pub fn from_chapters(id: String, chapters: Vec<Fixture>) -> Result<Self, String> {
        let lang = chapters
            .first()
            .ok_or_else(|| format!("{id} 没有章节"))?
            .lang;
        let mut fixture = Fixture {
            id,
            lang,
            lines: vec![],
            gold: Gold {
                segments: vec![],
                characters: vec![],
            },
        };
        let mut starts = vec![];
        for mut chapter in chapters {
            if chapter.lang != lang
                || chapter.lines.len() != chapter.gold.segments.len()
                || chapter.gold.segments.iter().enumerate().any(|(i, g)| {
                    g.index != i
                        || !matches!(
                            (g.kind.as_str(), &g.speaker),
                            ("dialogue", Some(_)) | ("narration", None)
                        )
                })
            {
                return Err(format!("{} 语言、行号或金标类型不一致", chapter.id));
            }
            let offset = fixture.lines.len();
            starts.push(offset);
            for (line, g) in chapter.lines.iter_mut().zip(&mut chapter.gold.segments) {
                g.index += offset;
                line.segment_ids = vec![g.index as i64];
            }
            fixture.lines.extend(chapter.lines);
            fixture.gold.segments.extend(chapter.gold.segments);
            let characters = &mut fixture.gold.characters;
            for c in chapter.gold.characters {
                if let Some(existing) = characters.iter_mut().find(|e| e.name == c.name) {
                    existing.aliases.extend(c.aliases);
                    existing.aliases.sort();
                    existing.aliases.dedup();
                } else {
                    characters.push(c);
                }
            }
        }
        Ok(Self::prepare(fixture, starts))
    }

    pub fn fixture(&self) -> &Fixture {
        &self.fixture
    }

    /// 返回全书行偏移、章内批次与对应线索，供替身回放使用。
    pub fn batches(&self) -> impl Iterator<Item = (usize, &Batch, &[Option<RuleHint>])> {
        self.batches.iter().map(|(start, batch)| {
            (
                *start,
                batch,
                &self.hints[*start..*start + batch.lines.len()],
            )
        })
    }

    /// 与 [`Self::predict`] 相同，但按有档案时的一次判定走（档案是空的，全靠当场登记）。
    pub async fn predict_at_once(&self, engine: &dyn LlmEngine) -> Result<Predictions, StepError> {
        let mut roster = Roster::new(Vec::new());
        roster.informed = true;
        self.predict_from(Some(engine), roster).await
    }

    /// 名单已经齐全的一次判定：取金标的人名和别名当档案，逐句答案不参与。
    /// 是建好全书档案后的理想情形，档案本身的错漏不算在内。
    pub async fn predict_known(&self, engine: &dyn LlmEngine) -> Result<Predictions, StepError> {
        let people = self.fixture.gold.characters.iter().map(|c| RosterEntry {
            name: c.name.clone(),
            aliases: c.aliases.clone(),
            gender: aw_project::Gender::Unknown,
            age: aw_project::AgeGroup::Unknown,
            description: String::new(),
            existing_id: None,
            first_seen_segment: None,
            person_id: None,
        });
        let mut roster = Roster::new(people.collect());
        roster.informed = true;
        self.predict_from(Some(engine), roster).await
    }

    /// 每轮从空角色表开始。跨章只共享角色，不把上一章的旁白当作当前章的规则线索。
    pub async fn predict(&self, engine: Option<&dyn LlmEngine>) -> Result<Predictions, StepError> {
        self.predict_from(engine, Roster::new(Vec::new())).await
    }

    async fn predict_from(
        &self,
        engine: Option<&dyn LlmEngine>,
        mut roster: Roster,
    ) -> Result<Predictions, StepError> {
        let n = self.fixture.lines.len();
        let mut out = Predictions {
            speakers: vec![None; n],
            confidence: vec![None; n],
        };
        let Some(engine) = engine else {
            for (s, hint) in out.speakers.iter_mut().zip(&self.hints) {
                *s = hint.as_ref().and_then(|h| h.candidate.clone());
            }
            return Ok(out);
        };
        for (&(start, ref b), following) in self.batches.iter().zip(&self.following) {
            let slice = &self.hints[start..start + b.lines.len()];
            let lang = self.fixture.lang;
            let outcome = cast_prepared(engine, lang, b, slice, &mut roster, following).await?;
            for (i, cast) in outcome.lines.into_iter().enumerate() {
                if let Some(c) = cast {
                    out.speakers[start + i] = c.speaker;
                    out.confidence[start + i] = Some(c.confidence);
                }
            }
        }
        for name in out.speakers.iter_mut().flatten() {
            if let Some(entry) = roster.resolve(name) {
                name.clone_from(&entry.name);
            }
        }
        Ok(out)
    }
}

/// 所有比值均为（事件数，样本数）。分母为零表示无样本。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub batches: usize,
    pub group_hits: (usize, usize),
    pub split_characters: (usize, usize),
    pub merged_predictions: (usize, usize),
    /// 章内批界、章界前后各五句金标台词，重叠窗口在各自指标中只计一次。
    pub batch_errors: (usize, usize),
    pub chapter_errors: (usize, usize),
    /// 首批之后首次发言的角色，在首个发言批次内没有命中独立新分组即算漏检。
    pub missed_newcomers: (usize, usize),
    pub quote_precision: (usize, usize),
    pub quote_recall: (usize, usize),
    pub narration_assigned: (usize, usize),
    /// 仅统计有置信度的金标台词。漏检以错误句为分母，误报以正确句为分母。
    pub missed_errors: (usize, usize),
    pub false_alarms: (usize, usize),
}

fn observe(rate: &mut (usize, usize), event: bool) {
    rate.0 += usize::from(event);
    rate.1 += 1;
}

impl Book {
    pub fn metrics(&self, pred: &Predictions, threshold: f32) -> Metrics {
        let groups = grouping(&self.fixture, &pred.speakers);
        let mut m = Metrics {
            batches: self.batches.len(),
            split_characters: (groups.split, groups.golds),
            merged_predictions: (groups.merged, groups.predictions),
            ..Default::default()
        };
        let mut dialogue = vec![];
        for g in &self.fixture.gold.segments {
            let detected = self
                .fixture
                .lines
                .get(g.index)
                .is_some_and(|line| line.kind == LineKind::Dialogue);
            let spoken = g.kind == "dialogue";
            if detected {
                observe(&mut m.quote_precision, spoken);
            }
            if spoken {
                observe(&mut m.quote_recall, detected);
                if let Some(name) = &g.speaker {
                    dialogue.push((g.index, name));
                }
            } else {
                observe(
                    &mut m.narration_assigned,
                    matches!(pred.speakers.get(g.index), Some(Some(_))),
                );
            }
        }

        // 在金标台词序号上开窗，旁白和误识别的引用不挤占五句窗口。
        let mut near_batch = vec![false; dialogue.len()];
        let mut near_chapter = vec![false; dialogue.len()];
        let mark = |window: &mut [bool], start: usize| {
            let pos = dialogue.partition_point(|&(line, _)| line < start);
            window[pos.saturating_sub(5)..(pos + 5).min(dialogue.len())].fill(true);
        };
        for &start in self.chapter_starts.iter().skip(1) {
            mark(&mut near_chapter, start);
        }
        for (start, b) in &self.batches {
            if b.no > 0 {
                mark(&mut near_batch, *start);
            }
        }
        let mut debut = HashMap::new();
        let mut first_use = HashMap::new();
        for (i, (&(line, name), hit)) in dialogue.iter().zip(groups.correct).enumerate() {
            observe(&mut m.group_hits, hit);
            if near_batch[i] {
                observe(&mut m.batch_errors, !hit);
            }
            if near_chapter[i] {
                observe(&mut m.chapter_errors, !hit);
            }
            let batch = self.batches.partition_point(|(start, _)| *start <= line);
            let (first, seen) = debut.entry(name).or_insert((batch, false));
            if let Some(Some(speaker)) = pred.speakers.get(line) {
                // 老角色被大量复用给新人时，全书最优匹配可能把老名字配给新人。
                let since = first_use.entry(normalize_name(speaker)).or_insert(batch);
                *seen |= hit && *first == batch && *since == batch;
            }
            if let Some(&Some(c)) = pred.confidence.get(line) {
                if hit {
                    observe(&mut m.false_alarms, c < threshold);
                } else {
                    observe(&mut m.missed_errors, c >= threshold);
                }
            }
        }
        for (batch, seen) in debut.into_values() {
            if batch > 1 {
                observe(&mut m.missed_newcomers, !seen);
            }
        }
        m
    }
}
