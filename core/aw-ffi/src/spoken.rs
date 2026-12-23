// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 单句实际会用的声音和费用，以及批量修改朗读稿。

use crate::errors::ProjectError;
use crate::project::Project;

/// 重新合成这一句时渲染器会用的声音。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SegmentVoice {
    pub voice_id: String,
    pub cloud: bool,
    /// 计费字数；本机声音、停顿和空白句为 0。
    pub billed_chars: u64,
    pub cost_micro_yuan: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpokenEdit {
    pub id: i64,
    pub text: String,
}

#[uniffi::export]
impl Project {
    /// 与调度器用同一套规则（单人模式、旁白、单句换声音、没分配声音时的兜底）。
    /// `voice_id_default` 同渲染器配置的默认声音。不看缓存，已就绪的云端句也给出费用；
    /// 也不看“只用本机”和火山是否已配置。
    pub fn segment_voice(
        &self,
        segment_id: i64,
        voice_id_default: String,
        price_micro_yuan_per_10k_chars: u64,
    ) -> Result<SegmentVoice, ProjectError> {
        let opts = aw_render::EstimateOptions {
            voice_id_default,
            price_micro_per_10k_chars: price_micro_yuan_per_10k_chars,
        };
        let v = aw_render::segment_voice(&*self.lock()?, segment_id, &opts)?;
        Ok(SegmentVoice {
            voice_id: v.voice_id,
            cloud: v.cloud,
            billed_chars: v.billed_chars,
            cost_micro_yuan: v.cost_micro,
        })
    }

    /// 批量覆盖朗读稿，原文不动，整批一步撤销。`revision` 与当前修订号不符时整批拒绝（Invalid）。
    /// 文字没变的句子跳过，返回改动的句数；可以改成空串，这样的句子不合成。
    pub fn set_spoken_texts(
        &self,
        revision: i64,
        edits: Vec<SpokenEdit>,
    ) -> Result<u32, ProjectError> {
        let edits: Vec<_> = edits.into_iter().map(|e| (e.id, e.text)).collect();
        Ok(self.lock()?.set_spoken_texts(revision, &edits)?)
    }
}
