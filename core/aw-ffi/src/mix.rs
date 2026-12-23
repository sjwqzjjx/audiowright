// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 混音设置和快照。工程中不存绝对路径，磁盘素材按解码后的双声道内容寻址。
mod bus;
mod dialogue;
mod place;
mod source;
mod stems;
use crate::{AudioError, Project, assemble::Planned};
use aw_dsp::DspError;
use aw_project::{AssemblySegment, MixAnchor};
pub(crate) use bus::{MixBus, Seam};
pub use dialogue::DialogueClip;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
pub use stems::StemExport;

#[derive(Debug, Clone, PartialEq, uniffi::Record, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MixSettings {
    pub fingerprint: String,
    pub name: String,
    pub kind: String,
    pub frames: i64,
    pub range_mode: String,
    pub offset_ms: i32,
    pub duration_ms: u32,
    pub gain_db: f32,
    pub pan: f32,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub looping: bool,
    pub loop_start: u64,
    pub loop_end: u64,
    pub crossfade_ms: u32,
    pub free_tail: bool,
    pub muted: bool,
    pub duck_db: f32,
    pub attack_ms: u32,
    pub release_ms: u32,
    pub lookahead_ms: u32,
    pub hold_ms: u32,
}

impl MixSettings {
    pub fn new(fingerprint: String, name: String, kind: String, frames: i64) -> Self {
        Self {
            fingerprint,
            name,
            kind,
            frames,
            range_mode: "once".into(),
            offset_ms: 0,
            duration_ms: 5000,
            gain_db: 0.,
            pan: 0.,
            fade_in_ms: 0,
            fade_out_ms: 0,
            looping: false,
            loop_start: 0,
            loop_end: 0,
            crossfade_ms: 0,
            free_tail: false,
            muted: false,
            duck_db: 0.,
            attack_ms: 80,
            release_ms: 400,
            lookahead_ms: 80,
            hold_ms: 180,
        }
    }
    fn validate(&self) -> Result<(), AudioError> {
        let end = if self.loop_end == 0 {
            self.frames as u64
        } else {
            self.loop_end
        };
        if self.fingerprint.len() != 64
            || !self
                .fingerprint
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || self.name.trim().is_empty()
            || self.name.len() > 512
            || !matches!(self.kind.as_str(), "music" | "ambience" | "sfx")
            || !matches!(
                self.range_mode.as_str(),
                "once" | "fixed" | "range" | "scene" | "chapter"
            )
            || !(1..=48_000 * 60 * 60 * 12_i64).contains(&self.frames)
            || self.offset_ms.unsigned_abs() > 3_600_000
            || !(1..=43_200_000).contains(&self.duration_ms)
            || !(-96.0..=12.0).contains(&self.gain_db)
            || !(-1.0..=1.0).contains(&self.pan)
            || self.fade_in_ms.max(self.fade_out_ms) > 3_600_000
            || self.crossfade_ms > 60_000
            || self.loop_start >= end
            || end > self.frames as u64
            || !(0.0..=36.0).contains(&self.duck_db)
            || self
                .attack_ms
                .max(self.release_ms)
                .max(self.hold_ms)
                .max(self.lookahead_ms)
                > 10_000
        {
            return Err(invalid("请检查素材指纹、声道、循环区间和音量设置"));
        }
        Ok(())
    }
}

fn invalid(msg: impl Into<String>) -> AudioError {
    AudioError::Invalid {
        message: msg.into(),
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MixClip {
    pub id: i64,
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub scene_end: Option<i64>,
    pub settings: MixSettings,
}

#[derive(Clone, Debug, PartialEq)]
struct Clip {
    info: MixClip,
    first: Option<MixAnchor>,
    last: Option<MixAnchor>,
    scene_end: Option<MixAnchor>,
}

const fn frames(ms: u32) -> u64 {
    ms as u64 * 48
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MixIssueKind {
    /// 素材文件缺失或内容不符，该轨静音。
    MissingSound,
    /// 找不到可放的位置，该轨不会出现在成品里。
    NoPlace,
}

/// 一条放不进成品的音轨。`message` 可直接显示。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MixIssue {
    pub chapter_id: i64,
    pub clip_id: i64,
    pub name: String,
    pub kind: MixIssueKind,
    pub message: String,
}

/// 素材打不开时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sounds {
    /// 只排时间线，不打开素材（纯人声成品要保留自由尾音的时长）。
    Layout,
    /// 试听：缺哪条静音哪条，人声照常。
    Playback,
    /// 交付：打开时缺的记入清单，由用户决定；写到一半才读不出仍然报错。
    Delivery,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MixPlan {
    chapter: i64,
    root: PathBuf,
    clips: Vec<Clip>,
}

impl MixPlan {
    pub(crate) fn load(project: &aw_project::Project, chapter_id: i64) -> Result<Self, AudioError> {
        let clips = project
            .mix_rows(chapter_id)?
            .into_iter()
            .map(|r| {
                let settings: MixSettings = serde_json::from_str(&r.config)
                    .map_err(|_| invalid("音轨参数损坏，请检查项目版本"))?;
                settings.validate()?;
                let id = |a: Option<MixAnchor>| a.map(|a| a.id);
                Ok::<_, AudioError>(Clip {
                    info: MixClip {
                        id: r.id,
                        first: id(r.first),
                        last: id(r.last),
                        scene_end: id(r.scene_end),
                        settings,
                    },
                    first: r.first,
                    last: r.last,
                    scene_end: r.scene_end,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            chapter: chapter_id,
            root: project.path().join("sounds"),
            clips,
        })
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.clips.iter().all(|c| c.info.settings.muted)
    }
    /// 正文增删句子后更新锚点位置。已打开的流保留原来的音轨和参数。
    pub(crate) fn follow_text(&mut self, fresh: &Self) {
        for clip in &mut self.clips {
            if let Some(new) = fresh.clips.iter().find(|c| c.info.id == clip.info.id) {
                (clip.first, clip.last, clip.scene_end) = (new.first, new.last, new.scene_end);
            }
        }
    }
    /// `used` 与计划的时间线逐句对应；`horizon` 是第一句未读到的序号，整章时为 `None`。
    pub(crate) fn attach(
        &self,
        planned: &mut Planned,
        used: &[AssemblySegment],
        horizon: Option<u32>,
        sounds: Sounds,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), DspError> {
        if self.is_empty() {
            return Ok(());
        }
        let bus = MixBus::build(self, planned, used, horizon, sounds, stop)?;
        planned.mix = Some(std::sync::Arc::new(bus));
        Ok(())
    }
}

/// 有问题的音轨逐条列成一段文字。
pub(crate) fn issue_text(issues: &[MixIssue]) -> String {
    issues
        .iter()
        .map(|i| i.message.as_str())
        .collect::<Vec<_>>()
        .join("；")
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct MixPosition {
    pub id: i64,
    pub start_frame: u64,
    pub end_frame: u64,
}

#[uniffi::export]
impl Project {
    pub fn mix_positions(&self, chapter_id: i64) -> Result<Vec<MixPosition>, AudioError> {
        let (path, input) = crate::assemble::load_from(self, chapter_id, Default::default())?;
        if input.mix.is_empty() {
            return Ok(Vec::new());
        }
        let plan = crate::assemble::planned_chapter(&path, &input)?;
        Ok(plan.mix.as_ref().map(|b| b.positions()).unwrap_or_default())
    }
    /// 本章放不进成品的未静音音轨：素材缺失、原句已删或范围内没有可朗读的句子。
    /// 要核对素材内容，请在后台线程调用。人声没生成完时，
    /// 还没生成到的音轨只核对素材，不判断位置。
    pub fn mix_issues(&self, chapter_id: i64) -> Result<Vec<MixIssue>, AudioError> {
        let (path, input) = crate::assemble::load_from(self, chapter_id, Default::default())?;
        if input.mix.is_empty() {
            return Ok(Vec::new());
        }
        let plan = crate::assemble::planned_chapter(&path, &input)?;
        Ok(plan.mix.as_ref().map(|b| b.issues()).unwrap_or_default())
    }
    pub fn mix_clips(&self, chapter_id: i64) -> Result<Vec<MixClip>, AudioError> {
        let project = self.lock()?;
        Ok(MixPlan::load(&project, chapter_id)?
            .clips
            .into_iter()
            .map(|c| c.info)
            .collect())
    }
    pub fn save_mix_clip(
        &self,
        revision: i64,
        id: Option<i64>,
        first: i64,
        last: i64,
        settings: MixSettings,
    ) -> Result<i64, AudioError> {
        settings.validate()?;
        let config = serde_json::to_string(&settings).map_err(|e| invalid(e.to_string()))?;
        Ok(self
            .lock()?
            .save_mix_row(revision, id, first, last, &config)?)
    }
    pub fn delete_mix_clip(&self, revision: i64, id: i64) -> Result<(), AudioError> {
        Ok(self.lock()?.delete_mix_row(revision, id)?)
    }
}
