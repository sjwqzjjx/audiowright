// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出一章之前的准备：做计划、接音轨、测响度，并在写文件之前核对放不进成品的音轨。

use aw_dsp::PROJECT_RATE;

use super::{Job, Version};
use crate::assemble::{ChapterInput, Planned, bus_analysis, cached_analysis, plan_segments};
use crate::export::MixedMaster;
use crate::export::api::{ExportError, ExportedFile};
use crate::export::layout::{FileChapter, FilePlan};
use crate::export::settings::LoudnessPreset;
use crate::mix::{MixIssue, Sounds};

/// 报错时最多逐个列出这么多已完成的章。
const FINISHED_LIST_LIMIT: usize = 8;

impl Job<'_> {
    /// 一章做好计划、测好响度（Measuring 阶段）。
    pub(super) fn prepare(
        &self,
        chapter: &FileChapter,
    ) -> Result<(Planned, aw_dsp::ChapterLevels), ExportError> {
        let input = &self.ctx.inputs[&chapter.chapter_id];
        // 快照路径只在本次任务内有效，不写入播放的计划缓存；逐句分析按缓存文件名和处理
        // 采样率复用（快照是同名硬链接），导出不必把全书重新解码分析一遍。
        let stop = || self.cancel.is_cancelled();
        if self.version == Version::Original {
            let planned = plan_segments(&input.segments, true, None, &mut self.analyzer())?;
            let levels = planned.levels(&stop)?;
            return Ok((planned, levels));
        }
        // 单独导出纯人声也按音轨排时间线，保留自由尾音的时间，但不需要素材。
        let sounds = match self.version {
            Version::Voice => Sounds::Layout,
            _ => Sounds::Delivery,
        };
        let mut planned = self.plan_bus(input, sounds)?;
        let issues = planned.mix.as_ref().map(|b| b.issues()).unwrap_or_default();
        if self.version == Version::Voice {
            planned.mix = None;
        } else if !issues.is_empty() && !self.accept_mix_issues {
            // 开头核对过之后素材才丢。用户没同意缺音轨，不能接着写。
            return Err(ExportError::MixIssues {
                message: "导出途中有音轨的素材丢失".into(),
                issues: titled(chapter, issues).collect(),
            });
        } else {
            let plan = std::sync::Arc::make_mut(&mut planned.plan);
            plan.warnings.extend(
                issues
                    .into_iter()
                    .map(|i| format!("{}，成品中没有这条音轨", i.message)),
            );
        }
        // 标准响度以纯人声为准（见 `Planned::basis`），平台预设按整份成品实测。
        let levels = if self.ctx.settings.loudness == LoudnessPreset::Standard {
            plan_segments(&input.segments, true, None, &mut self.analyzer())?.levels(&stop)?
        } else {
            MixedMaster::measure(&planned, self.ctx.settings.channels.count(), &stop)?
        };
        Ok((planned, levels))
    }

    fn analyzer(
        &self,
    ) -> impl FnMut(
        &aw_dsp::Segment<aw_dsp::WavSource>,
        &aw_dsp::WavSource,
        u32,
    ) -> Result<aw_dsp::SegmentAnalysis, aw_dsp::DspError> {
        |seg, src, rate| {
            if self.cancel.is_cancelled() {
                return Err(aw_dsp::DspError::Cancelled);
            }
            cached_analysis(seg, src, rate)
        }
    }

    /// 48 kHz 工程时钟上的计划，接好音轨。
    fn plan_bus(&self, input: &ChapterInput, sounds: Sounds) -> Result<Planned, ExportError> {
        let mut planned = plan_segments(
            &input.segments,
            true,
            Some(PROJECT_RATE),
            &mut |seg, src, rate| bus_analysis(seg, src, rate, &mut self.analyzer()),
        )?;
        input
            .mix
            .attach(&mut planned, &input.segments, None, sounds, &|| {
                self.cancel.is_cancelled()
            })?;
        Ok(planned)
    }

    /// 几章里放不进成品的音轨，消息带章名。
    fn issues_in<'c>(
        &self,
        chapters: impl Iterator<Item = &'c FileChapter>,
    ) -> Result<Vec<MixIssue>, ExportError> {
        let mut issues = Vec::new();
        for ch in chapters {
            self.check_cancel()?;
            let input = &self.ctx.inputs[&ch.chapter_id];
            if input.mix.is_empty() {
                continue;
            }
            let planned = self.plan_bus(input, Sounds::Delivery)?;
            let found = planned.mix.as_ref().map(|b| b.issues()).unwrap_or_default();
            issues.extend(titled(ch, found));
        }
        Ok(issues)
    }

    /// 写文件之前逐章核对音轨。有放不进成品的就列出来，由用户决定。
    pub(super) fn check_mix(&self) -> Result<(), ExportError> {
        let issues = self.issues_in(self.ctx.files.iter().flat_map(|f| &f.chapters))?;
        if issues.is_empty() {
            return Ok(());
        }
        let message = format!("有 {} 条音轨放不进成品，还没有写任何文件。", issues.len());
        Err(ExportError::MixIssues { message, issues })
    }

    /// 写文件途中出错时，如果是素材丢失或损坏造成的，改报音轨清单，并说明已完成哪几章。
    /// 正在写的文件由写入器和占位守卫删掉，这里只补说明。
    pub(super) fn explain_lost_sound(
        &self,
        error: ExportError,
        plan: &FilePlan,
        done: &[ExportedFile],
    ) -> ExportError {
        let issues = match &error {
            _ if self.version != Version::Mix || self.accept_mix_issues => return error,
            ExportError::MixIssues { issues, .. } => issues.clone(),
            ExportError::Audio {
                segment_id: None, ..
            } => self.issues_in(plan.chapters.iter()).unwrap_or_default(),
            _ => return error,
        };
        if issues.is_empty() {
            return error;
        }
        let message = format!(
            "导出途中有 {} 条音轨的素材丢失或损坏，已停止。{}",
            issues.len(),
            finished(done)
        );
        ExportError::MixIssues { message, issues }
    }
}

fn titled(ch: &FileChapter, issues: Vec<MixIssue>) -> impl Iterator<Item = MixIssue> {
    issues.into_iter().map(|i| MixIssue {
        message: format!("{}：{}", ch.title, i.message),
        ..i
    })
}

/// 已写好的文件含哪几章。章按顺序写，多时只写首尾。
fn finished(done: &[ExportedFile]) -> String {
    let titles: Vec<_> = done
        .iter()
        .flat_map(|f| &f.chapters)
        .map(|c| format!("「{}」", c.title))
        .collect();
    match titles.as_slice() {
        [] => "没有写好的文件。".into(),
        [first, .., last] if titles.len() > FINISHED_LIST_LIMIT => {
            format!(
                "已完成 {} 章（{first}到{last}），文件已保留。",
                titles.len()
            )
        }
        all => format!("已完成 {} 章：{}，文件已保留。", all.len(), all.join("、")),
    }
}
