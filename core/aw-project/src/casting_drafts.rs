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
             d.batch_no FROM casting_draft d JOIN segment s ON s.id = d.segment_id \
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
            ) = row?;
            Ok(DraftLine {
                segment_id,
                speaker_name,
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
        let mut stmt = self.conn.prepare(
            "SELECT name, aliases_json, gender, age, description, first_seen_segment, \
             merge_into_json FROM casting_draft_character ORDER BY COALESCE(first_seen_segment, 0), name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (name, aliases, gender, age, description, first_seen_segment, merge_into) = row?;
            Ok(DraftCharacter {
                name,
                aliases: aliases_from_json(&aliases),
                gender: Gender::parse(&gender)?,
                age: AgeGroup::parse(&age)?,
                description,
                first_seen_segment,
                merge_into: aliases_from_json(&merge_into),
            })
        })
        .collect()
    }
}
