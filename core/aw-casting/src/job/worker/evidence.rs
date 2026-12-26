// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 复核记录和草稿共用带签名的批断点。只保存已校验的引用，展示时从当前正文取短摘录。

use super::{ChapterText, PlannedBatch, SavedPlan, body_digest};
use crate::{LineCast, Roster};
use aw_project::{CastingJobRow, DraftLine, Project, ProjectError};
use aw_text::Lang;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 旧断点只有前两项。无复核记录时仍写原来的二元组。
#[derive(Deserialize)]
pub(super) struct Snapshot(
    pub Vec<String>,
    pub Vec<(i64, String)>,
    #[serde(default)] pub Option<Audit>,
);

#[derive(Serialize, Deserialize)]
pub(super) struct Audit {
    epoch: i64,
    records: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    target: Vec<i64>,
    reason: String,
    original: String,
    decision: Decision,
}

#[derive(Serialize, Deserialize)]
enum Decision {
    Accepted {
        speaker: String,
        evidence: Vec<Citation>,
    },
    Rejected,
    Skipped(String),
    /// 复核请求失败，保留原判定并转人工。
    Failed(String),
}

#[derive(Serialize, Deserialize)]
struct Citation {
    line: usize,
    segment_ids: Vec<i64>,
}

pub(super) fn snapshot(
    extracted: Vec<String>,
    roster: &Roster,
    item: &PlannedBatch<'_>,
    casts: &[Option<LineCast>],
    epoch: i64,
) -> Result<String, ProjectError> {
    let batch = &item.batch;
    let mut records = Vec::new();
    // 全锁批会跳过判定，不能把上一批的复核结果再保存一次。
    if roster.last_review == Some((batch.chapter_id, batch.no, batch.start)) {
        for review in roster.local_reviews() {
            let i = review.line_index;
            let decision = if let Some(reason) = review.skipped {
                Decision::Skipped(reason.into())
            } else if let Some(reason) = review.failed {
                Decision::Failed(reason.into())
            } else if review.manual {
                Decision::Rejected
            } else {
                let speaker = casts[i]
                    .as_ref()
                    .and_then(|c| c.speaker.clone())
                    .ok_or_else(|| ProjectError::Invalid("复核结果缺少说话人".into()))?;
                let evidence = review
                    .evidence
                    .iter()
                    .map(|&line| Citation {
                        line,
                        // 批内已确认的句子不写入草稿，定位证据须用过滤锁定句之前的行表。
                        segment_ids: item.source[line - 1].segment_ids.clone(),
                    })
                    .collect();
                Decision::Accepted { speaker, evidence }
            };
            records.push(Record {
                target: batch.lines[i].segment_ids.clone(),
                original: review.original_speaker.clone(),
                reason: review.reason.into(),
                decision,
            });
        }
    }
    let audit = (!records.is_empty()).then_some(Audit { epoch, records });
    let raw = match audit {
        Some(audit) => serde_json::to_string(&(extracted, &roster.previous, audit)),
        None => serde_json::to_string(&(extracted, &roster.previous)),
    };
    raw.map_err(|_| ProjectError::Invalid("选角批次无法保存".into()))
}

pub(super) fn decode(raw: &str, epoch: i64) -> Option<Snapshot> {
    let state: Snapshot = serde_json::from_str(raw).ok()?;
    if state.2.as_ref().is_some_and(|audit| audit.epoch != epoch) {
        return None;
    }
    Some(state)
}

impl Record {
    fn describe(&self, item: &PlannedBatch<'_>, lang: Lang) -> Option<String> {
        let reason = &self.reason;
        let original = &self.original;
        Some(match &self.decision {
            Decision::Skipped(why) => format!("未发起自动复核 · {reason} · {why}，待人工确认"),
            Decision::Rejected => format!("自动复核未采纳 · {reason} · 无有效改判依据，待人工确认"),
            Decision::Failed(why) => format!("自动复核失败 · {reason} · {why}，待人工确认"),
            Decision::Accepted { speaker, evidence } => {
                let mut citations = Vec::new();
                for cite in evidence {
                    let index = cite.line.checked_sub(1)?;
                    if item.source.get(index)?.segment_ids != cite.segment_ids {
                        return None;
                    }
                    let line = item
                        .batch
                        .context
                        .iter()
                        .chain(&item.batch.lines)
                        .nth(index)?;
                    let shown = line.display_text(lang);
                    let mut text: String = shown.chars().take(48).collect();
                    if shown.chars().count() > 48 {
                        let tail: String = shown.chars().rev().take(24).collect();
                        text = format!(
                            "{}…{}",
                            text.chars().take(24).collect::<String>(),
                            tail.chars().rev().collect::<String>()
                        );
                    }
                    citations.push(format!("第{}行「{text}」", cite.line));
                }
                format!(
                    "自动复核已采纳 · {reason} · {original} → {speaker} · 第{}批证据 {}",
                    item.batch.no + 1,
                    citations.join("、")
                )
            }
        })
    }
}

/// 读取判完的章的复核记录。正文、锁定句没变且草稿与断点一致才展示。
pub(in crate::job) struct Reader {
    plan: SavedPlan,
    lang: Lang,
    names: HashMap<i64, String>,
}

impl Reader {
    pub(in crate::job) fn new(
        project: &Project,
        job: Option<&CastingJobRow>,
    ) -> Result<Option<Self>, ProjectError> {
        let Some(plan) = job
            .and_then(|j| serde_json::from_str::<SavedPlan>(&j.scope_json).ok())
            .filter(|p| p.review && p.version == crate::job::VERSION)
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            lang: project.book()?.language,
            names: plan.names(project)?,
            plan,
        }))
    }

    pub(in crate::job) fn chapter(
        &self,
        project: &Project,
        text: &ChapterText,
        epoch: i64,
        drafts: &HashMap<i64, DraftLine>,
    ) -> Result<HashMap<Vec<i64>, String>, ProjectError> {
        let mut notes = HashMap::new();
        if !project.casting_chapter_finished(text.id)? {
            return Ok(notes);
        }
        let plan = self.plan.chapter(project, text, self.lang, &self.names)?;
        let mut prior: HashMap<u32, Vec<DraftLine>> = HashMap::new();
        for d in text.segs.iter().filter_map(|s| drafts.get(&s.id)) {
            prior.entry(d.batch_no).or_default().push(d.clone());
        }
        for item in &plan.batches {
            let mut old = prior.remove(&item.batch.no).unwrap_or_default();
            old.sort_by_key(|d| d.segment_id);
            let Some((signature, raw)) = project.casting_checkpoint(text.id, item.batch.no)? else {
                break;
            };
            // 升级前存下的签名没有分段，判完的章仍有效时照常信任
            let intact = signature
                .split_once(':')
                .is_none_or(|(_, body)| body == body_digest(&old, &raw));
            let Some(Snapshot(_, _, audit)) = decode(&raw, epoch).filter(|_| intact) else {
                break;
            };
            for r in audit.into_iter().flat_map(|a| a.records) {
                if let Some(note) = r.describe(item, self.lang) {
                    notes.insert(r.target, note);
                }
            }
        }
        Ok(notes)
    }
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn old_snapshot_is_readable_but_wrong_epoch_and_damaged_records_are_rejected() {
        let legacy = decode(r#"[[],[[7,"林舟"]]]"#, 42).unwrap();
        assert_eq!(legacy.1, [(7, "林舟".to_string())]);
        assert!(legacy.2.is_none());
        let raw = r#"[[],[],{"epoch":7,"records":[{"target":[2],"reason":"说话标签冲突","original":"苏晴","decision":"Rejected"}]}]"#;
        assert!(decode(raw, 7).is_some());
        assert!(decode(raw, 8).is_none());
        assert!(decode(&raw.replace("Rejected", "Unknown"), 7).is_none());
    }
}
