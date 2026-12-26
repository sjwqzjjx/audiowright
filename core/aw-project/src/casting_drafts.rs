// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 读选角草稿：每句的草稿和草稿角色表。从 casting_store 拆出，纯搬移。

use crate::casting_store::{DraftCharacter, DraftLine, aliases_from_json};
use crate::{AgeGroup, Emotion, Gender, Project, ProjectError};

impl Project {
    pub fn casting_drafts(&self) -> Result<Vec<DraftLine>, ProjectError> {
        self.casting_drafts_in(None)
    }
    pub fn casting_drafts_in(&self, chapter: Option<i64>) -> Result<Vec<DraftLine>, ProjectError> {
        let filter = if chapter.is_some() {
            "AND s.chapter_id=?1"
        } else {
            "AND ?1 IS NULL"
        };
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT d.segment_id, d.speaker_name, d.emotion, d.intensity, d.confidence, d.rule_candidate, \
             d.batch_no, d.person_id FROM casting_draft d JOIN segment s ON s.id = d.segment_id \
             WHERE s.speaker_locked = 0 AND s.kind = 'Dialogue' {filter} ORDER BY d.segment_id",
        ))?;
        let rows = stmt.query_map([chapter], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, u32>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (
                segment_id,
                speaker_name,
                emotion,
                intensity,
                confidence,
                rule_candidate,
                batch_no,
                person_id,
            ) = row?;
            Ok(DraftLine {
                segment_id,
                speaker_name,
                person_id,
                emotion: Emotion::parse(&emotion)?,
                intensity: intensity as f32,
                confidence: confidence as f32,
                rule_candidate,
                batch_no,
            })
        })
        .collect()
    }

    pub fn casting_draft_characters(&self) -> Result<Vec<DraftCharacter>, ProjectError> {
        self.draft_characters_in(None)
    }

    /// 一章里新发现的人和多出来的别名。
    pub fn casting_draft_characters_in(
        &self,
        chapter: i64,
    ) -> Result<Vec<DraftCharacter>, ProjectError> {
        self.draft_characters_in(Some(chapter))
    }

    /// 按书中顺序，结果与各章完成的先后无关。
    fn draft_characters_in(
        &self,
        chapter: Option<i64>,
    ) -> Result<Vec<DraftCharacter>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT name, aliases_json, gender, age, description, first_seen_segment, \
             merge_into_json, person_id FROM casting_draft_character d \
             LEFT JOIN chapter c ON c.id = d.chapter_id WHERE ?1 IS NULL OR d.chapter_id = ?1 \
             ORDER BY COALESCE(c.idx, -1), COALESCE(first_seen_segment, 0), name",
        )?;
        let rows = stmt.query_map([chapter], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (name, aliases, gender, age, description, first_seen_segment, merge_into, person) =
                row?;
            Ok(DraftCharacter {
                name,
                aliases: aliases_from_json(&aliases),
                gender: Gender::parse(&gender)?,
                age: AgeGroup::parse(&age)?,
                description,
                first_seen_segment,
                merge_into: aliases_from_json(&merge_into),
                person_id: person,
            })
        })
        .collect()
    }
}
