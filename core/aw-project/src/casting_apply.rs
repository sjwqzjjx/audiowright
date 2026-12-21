// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用（设计 §3.4，一个事务）：建角色 / 合并别名 → 写每句说话人、情绪、强度、置信度
//! （跳过 speaker_locked 和已删除的句子）→ 内容变了的句子置过时 → 重算台词数 → 清空草稿和任务
//! → 给还没有声音的角色自动分配声音。

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params};

use crate::casting_store::{aliases_from_json, aliases_to_json};
use crate::characters::{STALE_SET, count, opt_age, opt_gender, refresh_line_counts};
use crate::{AgeGroup, Emotion, Gender, Project, ProjectError, intensity_tier};

/// 应用时要建或更新的角色。`key` 是 `PlanLine::character_key` 引用它的名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCharacter {
    pub key: String,
    pub existing_id: Option<i64>,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
}

/// 一句的结果。`character_key` 为空（未知或被拒绝的新角色）时不改说话人，只写情绪。
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLine {
    pub segment_id: i64,
    pub character_key: Option<String>,
    pub emotion: Emotion,
    pub intensity: f32,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ApplyPlan {
    pub characters: Vec<PlanCharacter>,
    pub lines: Vec<PlanLine>,
}

/// 自动分配声音的输入：本书的非旁白角色（含已有声音的，分配时要避开它们的声音）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCandidate {
    pub id: i64,
    pub name: String,
    pub gender: Gender,
    pub age: AgeGroup,
    pub line_count: u32,
    pub voice_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApplyStats {
    pub created: u32,
    pub updated_segments: u32,
    pub voices_assigned: u32,
}

/// 分配声音的回调：返回 (角色 id, 声音 id)，只应包含 voice_id 为空的角色。
pub type AssignVoices<'a> = dyn Fn(&[VoiceCandidate]) -> Vec<(i64, String)> + 'a;

impl Project {
    pub fn apply_casting(
        &self,
        plan: &ApplyPlan,
        assign: &AssignVoices<'_>,
    ) -> Result<ApplyStats, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let mut stats = ApplyStats::default();
        let mut ids: HashMap<&str, i64> = HashMap::new();
        for c in &plan.characters {
            let id = match c.existing_id {
                Some(id) => {
                    merge_into_existing(&tx, self.book_id, id, c)?;
                    id
                }
                None => {
                    stats.created += 1;
                    insert_character(&tx, self.book_id, c)?
                }
            };
            ids.insert(c.key.as_str(), id);
        }
        for l in &plan.lines {
            let target = l.character_key.as_deref().and_then(|k| ids.get(k).copied());
            if write_line(&tx, l, target)? {
                stats.updated_segments += 1;
            }
        }
        refresh_line_counts(&tx, self.book_id)?;
        // 应用选角结果即多人演播。原来是单人时，已就绪的台词是按书的默认声音合成的：
        // 全部置过时（含说话人没变的句子和锁定句），没变的会直接命中缓存
        let was_single: bool = tx.query_row(
            "SELECT narration_mode = 'single' FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        if was_single {
            tx.execute(
                "UPDATE book SET narration_mode = 'multi' WHERE id = ?1",
                [self.book_id],
            )?;
            tx.execute(
                &format!(
                    "UPDATE segment SET {STALE_SET} WHERE status = 'Ready' AND kind = 'Dialogue' \
                     AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?1)"
                ),
                [self.book_id],
            )?;
        }
        tx.execute("DELETE FROM casting_job WHERE book_id = ?1", [self.book_id])?;
        tx.execute("DELETE FROM casting_draft", [])?;
        tx.execute("DELETE FROM casting_draft_character", [])?;
        stats.voices_assigned = assign_voices(&tx, self.book_id, assign)?;
        tx.commit()?;
        Ok(stats)
    }
}

fn insert_character(
    tx: &Transaction<'_>,
    book_id: i64,
    c: &PlanCharacter,
) -> Result<i64, ProjectError> {
    tx.execute(
        "INSERT INTO character (book_id, name, aliases_json, gender, age, description) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            book_id,
            c.name,
            aliases_to_json(&c.aliases),
            c.gender.as_str(),
            c.age.as_str(),
            c.description
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// (name, aliases_json, gender, age, description)
type ExistingRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);
/// (character_id, emotion, intensity, speaker_locked)
type SegmentRow = (Option<i64>, Option<String>, Option<f64>, bool);

/// 已有角色：并入新别名；性别、年龄、描述是空或未知时用 AI 推断的补上（不覆盖用户设的）。
fn merge_into_existing(
    tx: &Transaction<'_>,
    book_id: i64,
    id: i64,
    c: &PlanCharacter,
) -> Result<(), ProjectError> {
    let row: Option<ExistingRow> = tx
        .query_row(
            "SELECT name, aliases_json, gender, age, description FROM character WHERE id = ?1 AND book_id = ?2",
            params![id, book_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((name, aliases, gender, age, description)) = row else {
        return Err(ProjectError::Invalid(format!("角色“{}”已经不存在", c.name)));
    };
    let mut merged = aliases_from_json(&aliases);
    for a in std::iter::once(&c.name).chain(&c.aliases) {
        if *a != name && !merged.contains(a) {
            merged.push(a.clone());
        }
    }
    let gender = match opt_gender(gender) {
        Gender::Unknown => c.gender,
        g => g,
    };
    let age = match opt_age(age) {
        AgeGroup::Unknown => c.age,
        a => a,
    };
    let description = description
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| c.description.clone());
    tx.execute(
        "UPDATE character SET aliases_json = ?1, gender = ?2, age = ?3, description = ?4 WHERE id = ?5",
        params![aliases_to_json(&merged), gender.as_str(), age.as_str(), description, id],
    )?;
    Ok(())
}

/// 写一句；返回内容（说话人、情绪、强度档位）是否变了。锁定或已删除的句子跳过。
fn write_line(
    tx: &Transaction<'_>,
    l: &PlanLine,
    target: Option<i64>,
) -> Result<bool, ProjectError> {
    let row: Option<SegmentRow> = tx
        .query_row(
            "SELECT character_id, emotion, intensity, speaker_locked FROM segment WHERE id = ?1",
            [l.segment_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((old_char, old_e, old_i, locked)) = row else {
        return Ok(false);
    };
    if locked {
        return Ok(false);
    }
    let new_char = target.or(old_char);
    let changed = new_char != old_char
        || old_e.as_deref() != Some(l.emotion.as_str())
        || old_i.is_none_or(|v| intensity_tier(v as f32) != intensity_tier(l.intensity));
    let stale = if changed {
        format!(", {STALE_SET}")
    } else {
        String::new()
    };
    tx.execute(
        &format!(
            "UPDATE segment SET character_id = ?1, emotion = ?2, intensity = ?3, confidence = ?4{stale} WHERE id = ?5"
        ),
        params![new_char, l.emotion.as_str(), f64::from(l.intensity), f64::from(l.confidence), l.segment_id],
    )?;
    Ok(changed)
}

fn assign_voices(
    tx: &Transaction<'_>,
    book_id: i64,
    assign: &AssignVoices<'_>,
) -> Result<u32, ProjectError> {
    let candidates: Vec<VoiceCandidate> = {
        let mut stmt = tx.prepare(
            "SELECT id, name, gender, age, line_count, voice_id FROM character \
             WHERE book_id = ?1 AND is_narrator = 0 ORDER BY line_count DESC, id",
        )?;
        stmt.query_map([book_id], |r| {
            Ok(VoiceCandidate {
                id: r.get(0)?,
                name: r.get(1)?,
                gender: opt_gender(r.get(2)?),
                age: opt_age(r.get(3)?),
                line_count: r.get(4)?,
                voice_id: r.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    let mut n = 0;
    for (id, voice) in assign(&candidates) {
        if !candidates
            .iter()
            .any(|c| c.id == id && c.voice_id.is_none())
        {
            continue;
        }
        tx.execute(
            "UPDATE character SET voice_id = ?1 WHERE id = ?2",
            params![voice, id],
        )?;
        tx.execute(
            &format!("UPDATE segment SET {STALE_SET} WHERE character_id = ?1 AND kind NOT IN ('Pause', 'Heading')"),
            [id],
        )?;
        n += 1;
    }
    Ok(count(n))
}
