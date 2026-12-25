// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 切换角色、声音或模型。预览不写项目，取消时直接释放计划。

use std::sync::Arc;

use crate::{CloudCostEstimate, Project, ProjectError};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceSwitchAssignment {
    pub character_id: i64,
    /// 空值表示清除角色声音，恢复继承。
    pub voice_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum VoiceSwitch {
    Narrator {
        voice_id: Option<String>,
    },
    Character {
        character_id: i64,
        voice_id: Option<String>,
    },
    Segment {
        segment_id: i64,
        voice_id: Option<String>,
    },
    /// 指定一句可覆盖手工锁，多句跳过手工锁。
    Speaker {
        segment_ids: Vec<i64>,
        character_id: i64,
    },
    /// 全书替换明确指定的声音，包括默认、角色和单句。
    Replace {
        from: String,
        to: String,
    },
    Batch {
        assignments: Vec<VoiceSwitchAssignment>,
    },
    /// 把角色 `from` 并进 `into`：全书台词（含锁定的）改归属，`from` 删掉，名字留作别名。
    Merge {
        from: i64,
        into: i64,
    },
    Model {
        model_profile: String,
    },
    /// 在同一个可撤销步骤中分别切换预设和克隆档位。
    Profiles {
        model_profile: String,
        clone_model_profile: String,
    },
}

impl From<VoiceSwitch> for aw_project::VoiceSwitch {
    fn from(change: VoiceSwitch) -> Self {
        match change {
            VoiceSwitch::Narrator { voice_id } => Self::Narrator(voice_id),
            VoiceSwitch::Character {
                character_id,
                voice_id,
            } => Self::Character(character_id, voice_id),
            VoiceSwitch::Segment {
                segment_id,
                voice_id,
            } => Self::Segment(segment_id, voice_id),
            VoiceSwitch::Speaker {
                segment_ids,
                character_id,
            } => Self::Speaker(segment_ids, character_id),
            VoiceSwitch::Replace { from, to } => Self::Replace(from, to),
            VoiceSwitch::Batch { assignments } => Self::Batch(
                assignments
                    .into_iter()
                    .map(|a| (a.character_id, a.voice_id))
                    .collect(),
            ),
            VoiceSwitch::Merge { from, into } => Self::Merge { from, into },
            VoiceSwitch::Model { model_profile } => Self::Model(model_profile),
            VoiceSwitch::Profiles {
                model_profile,
                clone_model_profile,
            } => Self::Profiles {
                model_profile,
                clone_model_profile,
            },
        }
    }
}

/// 保留不可变的原始计划，不把待执行的修改交给界面重建。没有项目连接或锁。
#[derive(Debug, uniffi::Object)]
pub struct VoiceSwitchTicket {
    plan: aw_project::VoiceSwitchPlan,
    cloud: CloudCostEstimate,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct VoiceSwitchPlan {
    pub revision: i64,
    /// 项目中有改动。即使无需合成也可能需要保存角色分配。
    pub changed: bool,
    pub segment_ids: Vec<i64>,
    pub chapter_ids: Vec<i64>,
    /// 暂不朗读的章里会作废的成品句数，不在 `segment_ids` 里。不为 0 时也要请用户确认。
    pub muted_ready: u32,
    /// 仅包含本次影响的朗读句，未扣除缓存命中，是费用上限。
    pub cloud: CloudCostEstimate,
    pub ticket: Arc<VoiceSwitchTicket>,
}

/// 与切换档位绑定的 App 偏好（JSON 文本，核心不解释）。from 是现在应有的值，to 是要换成的值。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingsStep {
    pub from: String,
    pub to: String,
}

/// 接受切换的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VoiceSwitchOutcome {
    /// 当前修订号，撤销用 replay_edit。没有改动时是原修订号。
    Applied { revision: i64 },
    /// 已切换，但太大没能进历史，不能撤销，之前的历史也清空了。
    AppliedWithoutUndo,
    /// 太大、无法撤销，什么都没写。用户同意后用 allow_permanent 再试。
    TooLargeToUndo,
}

fn check_ticket(plan: &VoiceSwitchPlan) -> Result<(), ProjectError> {
    let original = &plan.ticket.plan;
    if original.revision != plan.revision
        || original.changed != plan.changed
        || original.segment_ids != plan.segment_ids
        || original.chapter_ids != plan.chapter_ids
        || plan.ticket.cloud != plan.cloud
    {
        return Err(ProjectError::Invalid {
            message: "切换计划已改变，请重新预览".into(),
        });
    }
    Ok(())
}

#[uniffi::export]
impl Project {
    /// 模型相同、快照确定不同的就绪句数。只用于提示“模型版本已更新”，不改状态。
    pub fn outdated_count(&self, model_profile: String) -> Result<u32, ProjectError> {
        Ok(self.open_reader()?.outdated_count(&model_profile)?)
    }

    /// 下一步撤销 / 重做要连带还原的偏好，没有绑定时为空。在 replay_edit 之前用同一修订号调用。
    pub fn replay_settings(
        &self,
        revision: i64,
        redo: bool,
    ) -> Result<Option<SettingsStep>, ProjectError> {
        Ok(self
            .open_reader()?
            .replay_settings(revision, redo)?
            .map(|s| SettingsStep {
                from: s.from,
                to: s.to,
            }))
    }

    /// 同 accept_voice_switch，另把切换前后的偏好记进这一步历史；太大无法撤销时先不写，
    /// 由界面征得同意后用 allow_permanent 重试。
    pub fn apply_voice_switch(
        &self,
        plan: VoiceSwitchPlan,
        settings: Option<SettingsStep>,
        allow_permanent: bool,
    ) -> Result<VoiceSwitchOutcome, ProjectError> {
        check_ticket(&plan)?;
        let settings = settings.map(|s| aw_project::SettingsStep {
            from: s.from,
            to: s.to,
        });
        let outcome = self.lock()?.accept_voice_switch_with(
            &plan.ticket.plan,
            settings.as_ref(),
            allow_permanent,
        )?;
        Ok(match outcome {
            aw_project::SwitchOutcome::Applied(revision) => {
                VoiceSwitchOutcome::Applied { revision }
            }
            aw_project::SwitchOutcome::AppliedWithoutUndo => VoiceSwitchOutcome::AppliedWithoutUndo,
            aw_project::SwitchOutcome::TooLargeToUndo => VoiceSwitchOutcome::TooLargeToUndo,
        })
    }

    /// 章内批改只选未锁定台词。规则候选整章计算一次，避免逐句重新扫描。
    pub fn speaker_switch_ids(
        &self,
        chapter_id: i64,
        from: Option<i64>,
        candidate: Option<String>,
    ) -> Result<Vec<i64>, ProjectError> {
        let reader = self.open_reader()?;
        let matching = match (from, candidate) {
            (None, Some(name)) => Some(
                aw_casting::same_rule_pattern_segments(&reader, chapter_id, &name)?
                    .into_iter()
                    .collect::<std::collections::HashSet<_>>(),
            ),
            (Some(_), None) => None,
            _ => {
                return Err(ProjectError::Invalid {
                    message: "请选择一个说话人或规则候选".into(),
                });
            }
        };
        Ok(reader
            .segments(chapter_id, 0, u32::MAX)?
            .into_iter()
            .filter(|s| s.kind == aw_project::SegmentKind::Dialogue && !s.speaker_locked)
            .filter(|s| {
                matching
                    .as_ref()
                    .map_or_else(|| s.character_id == from, |set| set.contains(&s.id))
            })
            .map(|s| s.id)
            .collect())
    }

    /// 全书显式引用的所有非空声音 ID，去重并排序。含未启用的章节和未分台词的角色。
    pub fn referenced_voice_ids(&self) -> Result<Vec<String>, ProjectError> {
        Ok(self.open_reader()?.referenced_voice_ids()?)
    }

    /// 在后台调用。使用与渲染器相同的兜底声音和每万字符单价。
    pub fn preview_voice_switch(
        &self,
        change: VoiceSwitch,
        voice_id_default: String,
        price_micro_yuan_per_10k_chars: u64,
    ) -> Result<VoiceSwitchPlan, ProjectError> {
        let plan = self
            .open_reader()?
            .preview_voice_switch(change.into(), &voice_id_default)?;
        let mut cloud = CloudCostEstimate {
            segments: 0,
            chars: 0,
            cost_micro_yuan: 0,
        };
        for &chars in &plan.cloud_chars {
            cloud.segments = cloud.segments.saturating_add(1);
            cloud.chars = cloud.chars.saturating_add(chars);
            cloud.cost_micro_yuan =
                cloud
                    .cost_micro_yuan
                    .saturating_add(aw_render::cloud_cost_micro(
                        chars,
                        price_micro_yuan_per_10k_chars,
                    ));
        }
        Ok(VoiceSwitchPlan {
            revision: plan.revision,
            changed: plan.changed,
            segment_ids: plan.segment_ids.clone(),
            chapter_ids: plan.chapter_ids.clone(),
            muted_ready: plan.muted_ready,
            cloud,
            ticket: Arc::new(VoiceSwitchTicket { plan, cloud }),
        })
    }

    /// 停止渲染后接受。返回新修订号，撤销用 replay_edit；无改动时返回原修订号。
    /// 档位设置、授权、兜底声音和单价由调用方管理，外部设置变化后需要重新预览。
    pub fn accept_voice_switch(&self, plan: VoiceSwitchPlan) -> Result<i64, ProjectError> {
        check_ticket(&plan)?;
        Ok(self.lock()?.accept_voice_switch(&plan.ticket.plan)?)
    }
}
