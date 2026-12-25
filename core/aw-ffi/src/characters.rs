// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色列表、人工修正说话人 / 情绪与批量改（设计 §3.5、§3.6）。
//! 改了说话人或情绪的句子置过时（遵守 rev）；手动改过的句子锁定，之后选角和批量改都跳过它。

use crate::casting_types::{AgeGroup, CharacterInfo, Emotion};
use crate::errors::ProjectError;
use crate::project::Project;

/// 改名的结果。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RenameOutcome {
    Renamed,
    /// 新名字已经是另一个角色的名字或别名，什么都没改。
    Taken {
        character_id: i64,
        name: String,
    },
}

#[uniffi::export]
impl Project {
    /// 本书的角色：旁白在前，其余按台词数降序。
    pub fn characters(&self) -> Result<Vec<CharacterInfo>, ProjectError> {
        Ok(self
            .lock()?
            .characters()?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// 加一个角色，返回 id。名字为空或重名时报错。
    pub fn add_character(
        &self,
        name: String,
        gender: crate::casting_types::Gender,
        age: AgeGroup,
    ) -> Result<i64, ProjectError> {
        Ok(self
            .lock()?
            .add_character(&name, gender.into(), age.into())?)
    }

    /// 全书给角色改名，一步可撤销，不影响已合成的句子。选角没结束、名字不能用时报错。
    pub fn rename_character(
        &self,
        character_id: i64,
        name: String,
    ) -> Result<RenameOutcome, ProjectError> {
        let outcome = aw_casting::rename_character(&*self.lock()?, character_id, &name)?;
        Ok(match outcome {
            aw_casting::RenameOutcome::Renamed => RenameOutcome::Renamed,
            aw_casting::RenameOutcome::Taken { character_id, name } => {
                RenameOutcome::Taken { character_id, name }
            }
        })
    }

    /// 设置角色的声音（nil 清除）。该角色的句子置过时，返回置过时的句数。
    pub fn set_character_voice(
        &self,
        character_id: i64,
        voice_id: Option<String>,
    ) -> Result<u32, ProjectError> {
        Ok(self
            .lock()?
            .set_character_voice(character_id, voice_id.as_deref())?)
    }

    /// 改一句的说话人并锁定。返回说话人是否变了（1 / 0）。
    pub fn set_segment_speaker(
        &self,
        segment_id: i64,
        character_id: i64,
    ) -> Result<u32, ProjectError> {
        Ok(self.lock()?.set_segment_speaker(segment_id, character_id)?)
    }

    /// 本章所有判为 `from` 的台词改成 `to`（跳过锁定句），返回改了几句。
    pub fn reassign_speaker_in_chapter(
        &self,
        chapter_id: i64,
        from_character_id: i64,
        to_character_id: i64,
    ) -> Result<u32, ProjectError> {
        Ok(self.lock()?.reassign_speaker_in_chapter(
            chapter_id,
            from_character_id,
            to_character_id,
        )?)
    }

    /// 这一句台词的规则候选说话人（如“张三说”里的“张三”）；没有为 nil。
    pub fn segment_rule_candidate(&self, segment_id: i64) -> Result<Option<String>, ProjectError> {
        Ok(aw_casting::segment_rule_candidate(
            &*self.lock()?,
            segment_id,
        )?)
    }

    /// 本章规则候选同为 `candidate` 的台词都改成 `to`（跳过锁定句），返回改了几句。
    pub fn assign_rule_pattern_in_chapter(
        &self,
        chapter_id: i64,
        candidate: String,
        to_character_id: i64,
    ) -> Result<u32, ProjectError> {
        let p = self.lock()?;
        let ids = aw_casting::same_rule_pattern_segments(&p, chapter_id, &candidate)?;
        Ok(p.set_speaker_for_segments(&ids, to_character_id)?)
    }

    /// 改一句的情绪与强度（0–1）。档位变了才置过时。
    pub fn set_segment_emotion(
        &self,
        segment_id: i64,
        emotion: Emotion,
        intensity: f32,
    ) -> Result<(), ProjectError> {
        Ok(self
            .lock()?
            .set_segment_emotion(segment_id, emotion.into(), intensity)?)
    }
}
