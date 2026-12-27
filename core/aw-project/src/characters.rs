// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色：列表、加角色、设声音；改说话人与批量改；改情绪（设计 §3.6）。
//! 改了说话人 / 情绪 / 声音的句子置 Stale、rev + 1；批量改跳过 `speaker_locked`，改完的句子也锁定。

use rusqlite::{OptionalExtension, params};

use crate::casting_store::{aliases_from_json, aliases_to_json};
use crate::{AgeGroup, Gender, Project, ProjectError};

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterInfo {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub is_narrator: bool,
    pub voice_id: Option<String>,
    /// 台词句数（审核应用时重算）。
    pub line_count: u32,
    /// AI 判给它的台词的平均置信度（0–1）；没有台词为 None。
    pub avg_confidence: Option<f32>,
}

pub(crate) fn opt_gender(s: Option<String>) -> Gender {
    s.and_then(|s| Gender::parse(&s).ok())
        .unwrap_or(Gender::Unknown)
}

pub(crate) fn opt_age(s: Option<String>) -> AgeGroup {
    s.and_then(|s| AgeGroup::parse(&s).ok())
        .unwrap_or(AgeGroup::Unknown)
}

impl Project {
    /// 本书的角色，旁白在前，其余按台词数降序、同数按 id。
    pub fn characters(&self) -> Result<Vec<CharacterInfo>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT k.id, k.name, k.aliases_json, k.gender, k.age, k.description, k.is_narrator, k.voice_id, \
                    k.line_count, a.confidence \
             FROM character k LEFT JOIN (SELECT character_id, AVG(confidence) AS confidence FROM segment \
                  WHERE kind = 'Dialogue' GROUP BY character_id) a ON a.character_id = k.id \
             WHERE k.book_id = ?1 ORDER BY k.is_narrator DESC, k.line_count DESC, k.id",
        )?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok(CharacterInfo {
                id: r.get(0)?,
                name: r.get(1)?,
                aliases: aliases_from_json(&r.get::<_, String>(2)?),
                gender: opt_gender(r.get(3)?),
                age: opt_age(r.get(4)?),
                description: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                is_narrator: r.get(6)?,
                voice_id: r.get(7)?,
                line_count: r.get(8)?,
                avg_confidence: r.get::<_, Option<f64>>(9)?.map(|v| v as f32),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 加一个角色。名字（去首尾空白后）为空或与已有角色同名时报 Invalid。
    pub fn add_character(
        &self,
        name: &str,
        gender: Gender,
        age: AgeGroup,
    ) -> Result<i64, ProjectError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ProjectError::Invalid("角色名不能为空".into()));
        }
        if self.characters()?.iter().any(|c| c.name == name) {
            return Err(ProjectError::Invalid(format!("已经有叫“{name}”的角色")));
        }
        let tx = self.edit("新增角色")?;
        tx.execute(
            "INSERT INTO character (book_id, name, aliases_json, gender, age) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![self.book_id, name, aliases_to_json(&[]), gender.as_str(), age.as_str()],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
}

/// 置过时的 SQL 片段（内容变化：说话人、情绪档位、声音）。
pub(crate) const STALE_SET: &str = "status = 'Stale', rev = rev + 1";

impl Project {
    fn ensure_character(&self, id: i64) -> Result<(), ProjectError> {
        let ok = self
            .conn
            .prepare_cached("SELECT 1 FROM character WHERE id = ?1 AND book_id = ?2")?
            .exists(params![id, self.book_id])?;
        if ok {
            Ok(())
        } else {
            Err(ProjectError::Invalid("找不到这个角色".into()))
        }
    }

    /// 设置角色的声音。声音真的变了才把这个角色的句子置过时，返回置了几句。
    pub fn set_character_voice(&self, id: i64, voice: Option<&str>) -> Result<u32, ProjectError> {
        self.ensure_character(id)?;
        let voice = voice.map(str::trim).filter(|v| !v.is_empty());
        let old: Option<String> =
            self.conn
                .query_row("SELECT voice_id FROM character WHERE id = ?1", [id], |r| {
                    r.get(0)
                })?;
        if old.as_deref() == voice {
            return Ok(0);
        }
        let tx = self.edit("更换角色声音")?;
        tx.execute(
            "UPDATE character SET voice_id = ?1 WHERE id = ?2",
            params![voice, id],
        )?;
        let n = tx.execute(
            &format!("UPDATE segment SET {STALE_SET} WHERE character_id = ?1 AND kind NOT IN ('Pause', 'Heading')"),
            [id],
        )?;
        tx.commit()?;
        Ok(count(n))
    }

    /// 改一句的说话人并锁定（之后选角和批量改都跳过它）。返回说话人是否变了（1 / 0）。
    pub fn set_segment_speaker(
        &self,
        segment_id: i64,
        character_id: i64,
    ) -> Result<u32, ProjectError> {
        self.ensure_character(character_id)?;
        let tx = self.edit("指定说话人")?;
        let n = tx.execute(
            &format!(
                "UPDATE segment SET character_id = ?1, {STALE_SET} WHERE id = ?2 \
                 AND kind IN ('Narration', 'Dialogue') AND character_id IS NOT ?1"
            ),
            params![character_id, segment_id],
        )?;
        let found = tx.execute(
            "UPDATE segment SET speaker_locked = 1, speaker_source = 'manual' WHERE id = ?1 AND kind IN ('Narration', 'Dialogue')",
            [segment_id],
        )?;
        if found == 0 {
            return Err(ProjectError::Invalid(
                "找不到这一句，或这一句不能设置说话人".into(),
            ));
        }
        self.refresh_readings(&tx, &[segment_id])?;
        refresh_line_counts(&tx, self.book_id)?;
        tx.commit()?;
        Ok(count(n))
    }

    /// “本章所有判为 A 的台词改成 B”：只改台词句、跳过锁定句，改完的句子锁定。返回改了几句。
    pub fn reassign_speaker_in_chapter(
        &self,
        chapter_id: i64,
        from: i64,
        to: i64,
    ) -> Result<u32, ProjectError> {
        self.ensure_character(to)?;
        if !self.has_chapter(chapter_id)? {
            return Err(ProjectError::Invalid("找不到这一章".into()));
        }
        let ids: Vec<i64> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM segment WHERE chapter_id = ?1 AND character_id = ?2 \
                 AND kind = 'Dialogue' AND speaker_locked = 0",
            )?;
            stmt.query_map(params![chapter_id, from], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        self.set_speaker_for_segments(&ids, to)
    }

    /// 把这些台词句的说话人改成 `to`（跳过锁定句和非台词句），改完的句子锁定。返回改了几句。
    pub fn set_speaker_for_segments(&self, ids: &[i64], to: i64) -> Result<u32, ProjectError> {
        self.ensure_character(to)?;
        let tx = self.edit("批量改角")?;
        let mut changed = 0;
        {
            let mut stmt = tx.prepare_cached(&format!(
                "UPDATE segment SET character_id = ?1, speaker_locked = 1, speaker_source = 'manual', {STALE_SET} \
                 WHERE id = ?2 AND kind = 'Dialogue' AND speaker_locked = 0 \
                 AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?3)"
            ))?;
            for &id in ids {
                changed += stmt.execute(params![to, id, self.book_id])?;
            }
        }
        self.refresh_readings(&tx, ids)?;
        refresh_line_counts(&tx, self.book_id)?;
        tx.commit()?;
        Ok(count(changed))
    }

    /// 改一句台词的情绪与强度（0–1）。情绪或强度档位变了才置过时。不锁定说话人。
    /// 旁白、标题等非台词句报 Invalid（设计：旁白固定中性）。
    pub fn set_segment_emotion(
        &self,
        id: i64,
        emotion: crate::Emotion,
        intensity: f32,
    ) -> Result<(), ProjectError> {
        if !(0.0..=1.0).contains(&intensity) {
            return Err(ProjectError::Invalid("情绪强度要在 0 到 1 之间".into()));
        }
        let tx = self.edit("调整情绪")?;
        let base = intensity;
        let intensity = crate::refine::effective(&self.text_identity(id)?.performance, base);
        let row: Option<(String, Option<String>, Option<f64>)> = self
            .conn
            .query_row(
                "SELECT kind, emotion, intensity FROM segment WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((kind, old_e, old_i)) = row else {
            return Err(ProjectError::Invalid("找不到这一句".into()));
        };
        if kind != crate::SegmentKind::Dialogue.as_str() {
            return Err(ProjectError::Invalid(
                "只有台词可以设置情绪，旁白固定为中性".into(),
            ));
        }
        let same = old_e.as_deref() == Some(emotion.as_str())
            && old_i.is_some_and(|v| {
                crate::intensity_tier(v as f32) == crate::intensity_tier(intensity)
            });
        let stale = if same { "" } else { STALE_SET };
        let sep = if same { "" } else { ", " };
        tx.execute(
            &format!("UPDATE segment SET emotion_locked=1,emotion_source='manual',base_intensity=?4,emotion = ?1, intensity = ?2{sep}{stale} WHERE id = ?3"),
            params![emotion.as_str(), f64::from(intensity), id, base],
        )?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 按台词句重算本书每个角色的 line_count。台词表只扫一遍：角色上千时逐个去数要几十秒。
pub(crate) fn refresh_line_counts(
    tx: &rusqlite::Transaction<'_>,
    book_id: i64,
) -> Result<(), ProjectError> {
    tx.execute(
        "WITH counted AS MATERIALIZED (SELECT character_id, COUNT(*) AS n FROM segment \
             WHERE kind = 'Dialogue' GROUP BY character_id) \
         UPDATE character SET line_count = \
             COALESCE((SELECT n FROM counted WHERE character_id = character.id), 0) \
         WHERE book_id = ?1",
        [book_id],
    )?;
    Ok(())
}
