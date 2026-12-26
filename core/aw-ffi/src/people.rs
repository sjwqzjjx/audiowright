// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 全书角色档案：查看与修改。选角任务运行、暂停、待审核时都能改：没判的章立即用新的，
//! 工程里的角色等任务应用或放弃后由 `settle_casting_people` 写入。

use crate::casting_types::{AgeGroup, Gender};
use crate::errors::ProjectError;
use crate::project::Project;

/// 并进某个人的条目，可以拆开。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MergedPerson {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingPerson {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    /// 全书被提到的次数。
    pub mentions: u32,
    pub chapter_count: u32,
    /// 已是工程角色时它的 id。
    pub character_id: Option<i64>,
    /// 名字像一类人（如“执法者”），请用户确认。
    pub maybe_group: bool,
    /// 用户标记“不是一个人”。
    pub excluded: bool,
    pub merged: Vec<MergedPerson>,
}

/// “可能是同一人”，等用户决定。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PersonHint {
    pub from: i64,
    pub from_name: String,
    pub into: i64,
    pub into_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingDossier {
    /// 是否已经认识过全书人物。
    pub ready: bool,
    pub people: Vec<CastingPerson>,
    pub hints: Vec<PersonHint>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PersonRename {
    Renamed,
    /// 这个名字已经是另一个人的名字或别名，什么都没改。
    Taken {
        person_id: Option<i64>,
        name: String,
    },
}

#[uniffi::export]
impl Project {
    pub fn casting_dossier(&self) -> Result<CastingDossier, ProjectError> {
        let d = aw_casting::dossier(&*self.lock()?)?;
        Ok(CastingDossier {
            ready: d.ready,
            people: d
                .people
                .into_iter()
                .map(|p| CastingPerson {
                    id: p.id,
                    name: p.name,
                    aliases: p.aliases,
                    gender: p.gender.into(),
                    age: p.age.into(),
                    description: p.description,
                    mentions: p.mentions,
                    chapter_count: p.chapter_count,
                    character_id: p.character_id,
                    maybe_group: p.maybe_group,
                    excluded: p.excluded,
                    merged: p
                        .merged
                        .into_iter()
                        .map(|(id, name)| MergedPerson { id, name })
                        .collect(),
                })
                .collect(),
            hints: d
                .hints
                .into_iter()
                .map(|h| PersonHint {
                    from: h.from,
                    from_name: h.from_name,
                    into: h.into,
                    into_name: h.into_name,
                    reason: h.reason,
                })
                .collect(),
        })
    }

    pub fn rename_casting_person(
        &self,
        person_id: i64,
        name: String,
    ) -> Result<PersonRename, ProjectError> {
        use aw_casting::PersonRename as R;
        Ok(
            match aw_casting::rename_person(&*self.lock()?, person_id, &name)? {
                R::Renamed => PersonRename::Renamed,
                R::Taken { person_id, name } => PersonRename::Taken { person_id, name },
            },
        )
    }

    pub fn set_casting_person_traits(
        &self,
        person_id: i64,
        gender: Gender,
        age: AgeGroup,
    ) -> Result<(), ProjectError> {
        Ok(aw_casting::set_person_traits(
            &*self.lock()?,
            person_id,
            gender.into(),
            age.into(),
        )?)
    }

    /// 把 `from` 并进 `into`，保留 `into` 的名字。返回工程里没能同时合并的角色个数
    /// （范围太大、合并后无法撤销，请在角色库里处理）。
    pub fn merge_casting_people(
        &self,
        from: i64,
        into: i64,
        voice_id_default: String,
    ) -> Result<u32, ProjectError> {
        Ok(aw_casting::merge_people(
            &*self.lock()?,
            from,
            into,
            &voice_id_default,
        )?)
    }

    /// 拆开并进来的条目。返回可能要重选的章；已判的台词不自动改。
    pub fn split_casting_person(&self, person_id: i64) -> Result<Vec<i64>, ProjectError> {
        Ok(aw_casting::split_person(&*self.lock()?, person_id)?)
    }

    /// 标记或取消“不是一个人”。返回可能要重选的章；已判的台词不自动改。
    pub fn mark_casting_person(
        &self,
        person_id: i64,
        not_a_person: bool,
    ) -> Result<Vec<i64>, ProjectError> {
        Ok(aw_casting::mark_person(
            &*self.lock()?,
            person_id,
            not_a_person,
        )?)
    }

    /// “不是同一人”：以后不再建议，也不会自动合并。
    pub fn dismiss_person_hint(&self, from: i64, into: i64) -> Result<(), ProjectError> {
        Ok(aw_casting::dismiss_person_hint(&*self.lock()?, from, into)?)
    }

    /// 重新整理：只留用户改过的条目，下次选角时重新认识全书人物。有选角任务时抛 Busy。
    pub fn reset_casting_people(&self) -> Result<(), ProjectError> {
        Ok(self.lock()?.reset_people()?)
    }

    /// 选角应用或放弃后，把任务期间对档案的修改写进工程。返回没能合并的角色个数。
    pub fn settle_casting_people(&self, voice_id_default: String) -> Result<u32, ProjectError> {
        Ok(aw_casting::settle_people(
            &*self.lock()?,
            &voice_id_default,
        )?)
    }
}
