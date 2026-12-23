// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 场景对白取样：复用正文的裁剪、句增益、停顿和章增益，听感与章节播放一致。
use super::invalid;
use crate::{
    AudioError, Project,
    assemble::{
        bus_analysis, cached_analysis, kept, load_chapter, plan_segments, planned_voice, unready,
    },
};
use aw_dsp::{ChapterLevels, Limiter, LoudnessPreset, PROJECT_RATE, PreMasterStream};
use std::collections::{HashMap, HashSet};

/// 对白里的一句，48 kHz 单声道小端 f32。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DialogueClip {
    pub segment_id: i64,
    /// 与前一句之间的停顿，首句为 0。
    pub lead_frames: u64,
    /// 空白句为空。
    pub pcm_f32le: Vec<u8>,
}

#[uniffi::export]
impl Project {
    /// 取同章连续的一段有声句。只要求所选句子已生成；句间的停顿句计入后一句的 `lead_frames`。
    /// 章增益按本章全部已生成的句子测量：整章生成完时与正文播放完全一致，否则是估计值。
    /// 逐句按 -3 dBTP 限幅，不含配乐。要读音频，请在后台线程调用。
    pub fn dialogue_clips(
        &self,
        chapter_id: i64,
        segment_ids: Vec<i64>,
    ) -> Result<Vec<DialogueClip>, AudioError> {
        let (path, mut input, rows) = {
            let guard = self.lock()?;
            (
                guard.path().to_path_buf(),
                load_chapter(&guard, chapter_id)?,
                guard.assembly_segments(chapter_id)?,
            )
        };
        let known: HashMap<_, _> = rows.iter().map(|s| (s.id, s)).collect();
        for id in &segment_ids {
            let s = known
                .get(id)
                .ok_or_else(|| invalid("所选句子已不在本章，请刷新后重试"))?;
            if kept(s, false) && unready(s) {
                return Err(invalid(format!("第 {} 句还没有生成人声", s.idx + 1)));
            }
        }
        input.segments.retain(|s| !unready(s));
        input.first_unready = None;
        let lufs = if rows.iter().all(|s| !kept(s, false) || !unready(s)) {
            planned_voice(&path, &input)?.measured(&|| false)?
        } else {
            plan_segments(&input.segments, true, None, &mut cached_analysis)?.measured(&|| false)?
        };
        let spec = LoudnessPreset::Standard.spec();
        let levels = ChapterLevels {
            lufs,
            rms_db: f64::NAN,
        };
        let gain = 10f64.powf(spec.gain_db(levels) / 20.) as f32;
        let p = plan_segments(
            &input.segments,
            true,
            Some(PROJECT_RATE),
            &mut |seg, src, rate| bus_analysis(seg, src, rate, &mut cached_analysis),
        )?;
        let wanted: HashSet<_> = segment_ids.iter().copied().collect();
        let mut stream = PreMasterStream::new(&p.plan, &p.segments);
        let mut clips = HashMap::new();
        for item in &p.plan.items {
            let id = p.segments[item.segment_index].id;
            if !wanted.contains(&id) {
                stream.skip(item.lead_silence + item.audio_len)?;
                continue;
            }
            stream.skip(item.lead_silence)?;
            let mut pcm = stream
                .next_block(item.audio_len as usize)?
                .unwrap_or_default();
            pcm.iter_mut().for_each(|x| *x *= gain);
            let mut limiter = Limiter::with_ceiling(PROJECT_RATE, spec.ceiling_db, true);
            let mut out = limiter.process(&pcm);
            out.extend(limiter.flush());
            let lead = if clips.is_empty() {
                0
            } else {
                item.lead_silence
            };
            clips.insert(id, (lead, out));
        }
        Ok(segment_ids
            .into_iter()
            .map(|id| {
                let (lead_frames, pcm) = clips.remove(&id).unwrap_or_default();
                DialogueClip {
                    segment_id: id,
                    lead_frames,
                    pcm_f32le: pcm.iter().flat_map(|x| x.to_le_bytes()).collect(),
                }
            })
            .collect())
    }
}
