// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色改名与合并。台词按编号归属角色，改名不动任何句子；合并见 `VoiceSwitch::Merge`。

use rusqlite::{Transaction, params};

use crate::casting_store::{aliases_from_json, aliases_to_json};
use crate::{AgeGroup, CastingState, CharacterInfo, Gender, Project, ProjectError};

impl Project {
    /// 选角没结束时草稿按名字指向角色，这时改名或合并会让审核结果对不上。
    pub(crate) fn ensure_casting_idle(&self) -> Result<(), ProjectError> {
        match self.casting_job()? {
            Some(job) if job.state != CastingState::Idle => Err(ProjectError::Busy(
                "选角还没结束，请先应用或放弃，再改角色名".into(),
            )),
            _ => Ok(()),
        }
    }

    /// 可以改名或合并的角色：存在、不是旁白。
    pub(crate) fn editable_character(&self, id: i64) -> Result<CharacterInfo, ProjectError> {
        let found = self.characters()?.into_iter().find(|c| c.id == id);
        match found {
            None => Err(ProjectError::Invalid("找不到这个角色".into())),
            Some(c) if c.is_narrator => {
                Err(ProjectError::Invalid("旁白不能改名，也不能合并".into()))
            }
            Some(c) => Ok(c),
        }
    }

    /// 全书改名，一步可撤销。旧名字留作别名，以后选角仍认得。名字是否可用由调用方先核对。
    pub fn rename_character(&self, id: i64, name: &str) -> Result<(), ProjectError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ProjectError::Invalid("角色名不能为空".into()));
        }
        let tx = self.edit("角色改名")?;
        self.ensure_casting_idle()?;
        let old = self.editable_character(id)?;
        if old.name == name {
            return Ok(());
        }
        let aliases = union(name, &old.aliases, [&old.name]);
        tx.execute(
            "UPDATE character SET name = ?1, aliases_json = ?2 WHERE id = ?3",
            params![name, aliases_to_json(&aliases), id],
        )?;
        crate::write::touch(&tx, self.book_id)?;
        tx.commit()
    }

    /// 改性别和年龄，一步可撤销。已分配的声音不变。
    pub fn set_character_traits(
        &self,
        id: i64,
        gender: Gender,
        age: AgeGroup,
    ) -> Result<(), ProjectError> {
        let tx = self.edit("修改角色资料")?;
        self.ensure_casting_idle()?;
        let old = self.editable_character(id)?;
        if (old.gender, old.age) == (gender, age) {
            return Ok(());
        }
        tx.execute(
            "UPDATE character SET gender = ?1, age = ?2 WHERE id = ?3",
            params![gender.as_str(), age.as_str(), id],
        )?;
        crate::write::touch(&tx, self.book_id)?;
        tx.commit()
    }
}

/// 别名并集，保持顺序，去掉重复的和主名。
fn union<'a>(
    name: &str,
    base: &'a [String],
    more: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    base.iter().chain(more).fold(Vec::new(), |mut all, a| {
        if a != name && !all.contains(a) {
            all.push(a.clone());
        }
        all
    })
}

/// 把 `from` 的全部句子（含锁定的，锁定状态不变）和名字并进 `into`，再删掉 `from`。
/// 性别、年龄、描述只补 `into` 没有的；`from` 单独设的读法不带过去。
/// 先改句子、最后删角色：撤销按相反顺序重放，角色先回来，外键才成立。
pub(crate) fn merge(
    tx: &Transaction<'_>,
    book_id: i64,
    from: &CharacterInfo,
    into: &CharacterInfo,
) -> Result<(), ProjectError> {
    tx.execute(
        "UPDATE segment SET character_id = ?1 WHERE character_id = ?2",
        params![into.id, from.id],
    )?;
    let aliases = union(
        &into.name,
        &into.aliases,
        std::iter::once(&from.name).chain(&from.aliases),
    );
    let gender = match into.gender {
        Gender::Unknown => from.gender,
        g => g,
    };
    let age = match into.age {
        AgeGroup::Unknown => from.age,
        a => a,
    };
    let description = if into.description.is_empty() {
        &from.description
    } else {
        &into.description
    };
    let old: String = tx.query_row(
        "SELECT aliases_json FROM character WHERE id = ?1",
        [into.id],
        |r| r.get(0),
    )?;
    if aliases_from_json(&old) != aliases
        || (gender, age, description) != (into.gender, into.age, &into.description)
    {
        tx.execute(
            "UPDATE character SET aliases_json = ?1, gender = ?2, age = ?3, description = ?4 WHERE id = ?5",
            params![aliases_to_json(&aliases), gender.as_str(), age.as_str(), description, into.id],
        )?;
    }
    crate::characters::refresh_line_counts(tx, book_id)?;
    tx.execute("DELETE FROM voice_rule WHERE character_id = ?1", [from.id])?;
    tx.execute("DELETE FROM character WHERE id = ?1", [from.id])?;
    Ok(())
}
