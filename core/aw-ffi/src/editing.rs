// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 编辑、场景和朗读设置。使用同一项目连接，操作和撤销由项目库的事务完成。
use crate::{Project, ProjectError};

#[derive(uniffi::Record)]
pub struct EditStatus {
    pub revision: i64,
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// 最近一步改动太多没能记入撤销历史（或规则升级清空了历史）时的中文说明，没有为空。
    pub notice: Option<String>,
}
#[derive(uniffi::Record)]
pub struct TextIdentity {
    pub uid: String,
    pub paragraph: String,
    pub version: i64,
    pub speaker_source: String,
    pub emotion_source: String,
    pub emotion_locked: bool,
    pub performance: String,
}
#[derive(uniffi::Record)]
pub struct ReadingRule {
    pub term: String,
    pub reading: String,
    pub character_id: Option<i64>,
}
#[derive(uniffi::Record)]
pub struct SceneInfo {
    pub id: i64,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub place: String,
    pub moment: String,
    pub people: String,
    pub locked: bool,
}
#[derive(uniffi::Record)]
pub struct RangeAnchor {
    pub id: i64,
    pub name: String,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub start_offset: Option<u32>,
    pub end_offset: Option<u32>,
    pub degraded: bool,
}
#[derive(uniffi::Enum)]
pub enum Performance {
    Restrained,
    Natural,
    Dramatic,
}

#[uniffi::export]
impl Project {
    pub fn audition_instruct(&self, id: i64) -> Result<Option<String>, ProjectError> {
        let line = self.lock()?.segment(id)?;
        Ok(line
            .emotion
            .and_then(|emotion| {
                aw_render::emotion_instruct(
                    emotion,
                    line.intensity.unwrap_or(aw_render::DEFAULT_INTENSITY),
                    line.lang,
                )
            })
            .map(str::to_owned))
    }

    pub fn review_version(&self) -> Result<i64, ProjectError> {
        Ok(self.lock()?.review_version()?)
    }

    pub fn draft_speakers(
        &self,
        chapter_id: i64,
    ) -> Result<std::collections::HashMap<i64, String>, ProjectError> {
        Ok(self
            .lock()?
            .casting_drafts_in(Some(chapter_id))?
            .into_iter()
            .filter_map(|line| Some((line.segment_id, line.speaker_name?)))
            .collect())
    }

    pub fn edit_status(&self) -> Result<EditStatus, ProjectError> {
        let s = self.lock()?.edit_status()?;
        Ok(EditStatus {
            revision: s.revision,
            undo: s.undo,
            redo: s.redo,
            notice: s.notice,
        })
    }

    /// 用户关掉历史说明（“知道了”）：清掉 notice，不改历史、不算一次编辑。
    pub fn dismiss_edit_notice(&self) -> Result<(), ProjectError> {
        Ok(self.lock()?.dismiss_edit_notice()?)
    }
    pub fn replay_edit(&self, revision: i64, redo: bool) -> Result<(), ProjectError> {
        Ok(self.lock()?.replay_edit(revision, redo)?)
    }
    pub fn text_identity(&self, id: i64) -> Result<TextIdentity, ProjectError> {
        let s = self.lock()?.text_identity(id)?;
        Ok(TextIdentity {
            uid: s.uid,
            paragraph: s.paragraph,
            version: s.version,
            speaker_source: s.speaker_source,
            emotion_source: s.emotion_source,
            emotion_locked: s.emotion_locked,
            performance: s.performance,
        })
    }
    pub fn insert_paragraph(&self, before: i64, text: String) -> Result<i64, ProjectError> {
        Ok(self.lock()?.insert_paragraph(before, &text)?)
    }
    pub fn remove_sentence(&self, id: i64, join_previous: bool) -> Result<(), ProjectError> {
        Ok(self.lock()?.remove_sentence(id, join_previous)?)
    }
    pub fn scenes(&self, chapter_id: i64) -> Result<Vec<SceneInfo>, ProjectError> {
        Ok(self
            .lock()?
            .scenes(chapter_id)?
            .into_iter()
            .map(|s| SceneInfo {
                id: s.id,
                start: s.start,
                end: s.end,
                place: s.place,
                moment: s.moment,
                people: s.people,
                locked: s.locked,
            })
            .collect())
    }
    pub fn scene_candidates(&self, chapter_id: i64) -> Result<Vec<i64>, ProjectError> {
        Ok(self.lock()?.scene_candidates(chapter_id)?)
    }
    pub fn save_scene(
        &self,
        start: i64,
        place: String,
        moment: String,
        people: String,
        locked: bool,
    ) -> Result<(), ProjectError> {
        Ok(self
            .lock()?
            .save_scene(start, &place, &moment, &people, locked)?)
    }
    pub fn merge_scene(&self, id: i64) -> Result<(), ProjectError> {
        Ok(self.lock()?.merge_scene(id)?)
    }
    pub fn anchors(&self, chapter_id: i64) -> Result<Vec<RangeAnchor>, ProjectError> {
        Ok(self
            .lock()?
            .anchors(chapter_id)?
            .into_iter()
            .map(|s| RangeAnchor {
                id: s.id,
                name: s.name,
                start: s.start,
                end: s.end,
                start_offset: s.start_offset,
                end_offset: s.end_offset,
                degraded: s.degraded,
            })
            .collect())
    }
    pub fn save_anchor(
        &self,
        id: Option<i64>,
        name: String,
        first: i64,
        last: i64,
        start_offset: Option<u32>,
        end_offset: Option<u32>,
    ) -> Result<(), ProjectError> {
        Ok(self
            .lock()?
            .save_anchor(id, &name, first, last, start_offset, end_offset)?)
    }
    pub fn delete_anchor(&self, id: i64) -> Result<(), ProjectError> {
        Ok(self.lock()?.delete_anchor(id)?)
    }
    pub fn reading_rules(&self) -> Result<Vec<ReadingRule>, ProjectError> {
        Ok(self
            .lock()?
            .reading_rules()?
            .into_iter()
            .map(|r| ReadingRule {
                term: r.term,
                reading: r.reading,
                character_id: r.character_id,
            })
            .collect())
    }
    pub fn change_reading(
        &self,
        role: Option<i64>,
        term: String,
        reading: Option<String>,
        preview: bool,
        revision: Option<i64>,
    ) -> Result<u32, ProjectError> {
        Ok(self
            .lock()?
            .change_reading(role, &term, reading.as_deref(), preview, revision)?)
    }
    pub fn reset_spoken(&self, id: i64) -> Result<(), ProjectError> {
        Ok(self.lock()?.reset_spoken(id)?)
    }
    pub fn set_edit_locks(
        &self,
        id: i64,
        speaker: bool,
        emotion: bool,
    ) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_edit_locks(id, speaker, emotion)?)
    }
    pub fn swap_speakers(
        &self,
        first: i64,
        last: i64,
        a: i64,
        b: i64,
        preview: bool,
        revision: Option<i64>,
    ) -> Result<u32, ProjectError> {
        Ok(self
            .lock()?
            .swap_speakers(first, last, a, b, preview, revision)?)
    }
    pub fn set_performance(
        &self,
        first: i64,
        last: i64,
        role: Option<i64>,
        mode: Performance,
    ) -> Result<u32, ProjectError> {
        let mode = match mode {
            Performance::Natural => aw_project::Performance::Natural,
            Performance::Restrained => aw_project::Performance::Restrained,
            Performance::Dramatic => aw_project::Performance::Dramatic,
        };
        Ok(self.lock()?.set_performance(first, last, role, mode)?)
    }
}
