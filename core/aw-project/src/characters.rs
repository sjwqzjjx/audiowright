// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色：列表、加角色、设声音；改说话人与批量改；改情绪（设计 §3.6）。
//! 改了说话人 / 情绪 / 声音的句子置 Stale、rev + 1；批量改跳过 `speaker_locked`，改完的句子也锁定。

use rusqlite::params;

use crate::casting_store::{aliases_from_json, aliases_to_json};
use crate::{AgeGroup, Gender, Project, ProjectError};

#[derive(Debug, Clone, PartialEq, Eq)]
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
            "SELECT id, name, aliases_json, gender, age, description, is_narrator, voice_id, line_count \
             FROM character WHERE book_id = ?1 ORDER BY is_narrator DESC, line_count DESC, id",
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
        self.conn.execute(
            "INSERT INTO character (book_id, name, aliases_json, gender, age) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![self.book_id, name, aliases_to_json(&[]), gender.as_str(), age.as_str()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
}
