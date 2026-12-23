// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 全书试配只返回建议，不改角色、单句覆盖或渲染状态。

use crate::{Project, ProjectError, VoiceEngineKind, VoiceInfo};
use aw_casting::voice_assignment::{AssignmentVoice, Plan, book_assignments};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceAssignmentRole {
    pub character_id: i64,
    pub name: String,
    pub line_count: u32,
    /// 没有适用音色时为空。已有声音即使不可用也保留原值，见冲突列表。
    pub voice_id: Option<String>,
    /// 已有角色配音，不能被试配覆盖。
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceAssignmentConflict {
    pub character_id: i64,
    /// 两人撞音时为另一角色。单个角色无可用声音时为空。
    pub other_character_id: Option<i64>,
    pub reason: String,
    pub turns: u32,
    pub scenes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceAssignmentPlan {
    /// 不含旁白，按台词数降序，同数按角色编号升序。
    pub roles: Vec<VoiceAssignmentRole>,
    pub conflicts: Vec<VoiceAssignmentConflict>,
    /// 相邻换人时使用同一声音的次数。
    pub adjacent_collisions: u64,
    /// 近场窗口内异角同音的共现次数，含相邻换人。
    pub scene_collisions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VoiceAssignmentPlans {
    pub greedy: VoiceAssignmentPlan,
    pub local_swap: VoiceAssignmentPlan,
}

impl From<Plan> for VoiceAssignmentPlan {
    fn from(plan: Plan) -> Self {
        Self {
            roles: plan
                .roles
                .into_iter()
                .map(|r| VoiceAssignmentRole {
                    character_id: r.character_id,
                    name: r.name,
                    line_count: r.line_count,
                    voice_id: r.voice_id,
                    locked: r.locked,
                })
                .collect(),
            conflicts: plan
                .conflicts
                .into_iter()
                .map(|c| VoiceAssignmentConflict {
                    character_id: c.character_id,
                    other_character_id: c.other_character_id,
                    reason: c.reason.into(),
                    turns: c.turns,
                    scenes: c.scenes,
                })
                .collect(),
            adjacent_collisions: plan.adjacent_collisions,
            scene_collisions: plan.scene_collisions,
        }
    }
}

#[uniffi::export]
impl Project {
    /// 在后台调用。传入当前完整可用目录（含已获授权、素材齐全的自定义音色）。
    /// 空目录不会回退到内置或云端。只读取项目，不合成、不发起网络请求。
    pub fn voice_assignment_plans(
        &self,
        available_voices: Vec<VoiceInfo>,
        local_only: bool,
    ) -> Result<VoiceAssignmentPlans, ProjectError> {
        self.recast_voice_plans(available_voices, local_only, Vec::new(), None)
    }

    /// 默认保留现有配音。只有用户选中的角色允许重新提案，最终写入仍需切换预览。
    /// voice_id_default 传渲染器的兜底声音：书没设默认声音时旁白实际用它，不能再分给角色。
    #[uniffi::method(default(voice_id_default = None))]
    pub fn recast_voice_plans(
        &self,
        available_voices: Vec<VoiceInfo>,
        local_only: bool,
        reconsider: Vec<i64>,
        voice_id_default: Option<String>,
    ) -> Result<VoiceAssignmentPlans, ProjectError> {
        let voices: Vec<_> = available_voices
            .into_iter()
            .map(|v| AssignmentVoice {
                id: v.id,
                engine: match v.engine {
                    VoiceEngineKind::Local => aw_casting::VoiceEngineKind::Local,
                    VoiceEngineKind::Volc => aw_casting::VoiceEngineKind::Volc,
                },
                gender: v.gender.into(),
                age: v.age.into(),
                languages: v.languages,
                style: v.style,
            })
            .collect();
        let plans = book_assignments(
            &self.open_reader()?,
            &voices,
            local_only,
            &reconsider.into_iter().collect(),
            voice_id_default.as_deref(),
        )?;
        Ok(VoiceAssignmentPlans {
            greedy: plans.greedy.into(),
            local_swap: plans.local_swap.into(),
        })
    }
}
