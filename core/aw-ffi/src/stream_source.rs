// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放流这一侧的章输入：只读到第一句未就绪的有声句为止，之后从那里增量往后读。
//!
//! 每次恢复只读新就绪的句子（外加一条聚合 SQL 核对已读部分有没有变），句子分析按句子 id
//! 记在本流里（未命中再查全局缓存），重做计划不读旧句子的音频。
//!
//! 已经播过的句子（在上一份计划里）变成未就绪（重新生成、改文字、失败）时不阻塞播放：
//! 沿用上一份计划里它的缓存文件（内容寻址，旧文件还在）；旧文件也没了就从计划里去掉。
//! 它重新就绪后换成新音频，播放位置由流按句子重新对齐。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use aw_dsp::{
    DEFAULT_SAMPLE_RATE, DspError, PROJECT_RATE, Segment, SegmentAnalysis, SegmentSource, WavSource,
};
use aw_project::{AssemblyDigest, AssemblySegment};

use crate::assemble::{
    ChapterInput, Planned, StreamOptions, cached_analysis, kept, plan_mixed, plan_segments,
    planned_chapter, unready,
};
use crate::audio_errors::AudioError;
use crate::mix::MixPlan;
use crate::project::Project;

/// 播放要停下来等的句子：留下的、还没有可用音频的有声句（跳过模式下失败句不算）。
fn blocks(s: &AssemblySegment, skip_failed: bool) -> bool {
    kept(s, skip_failed) && unready(s)
}

pub(crate) struct StreamSource {
    chapter_id: i64,
    /// 跳过失败句（播放用，见 `StreamOptions`）。
    skip_failed: bool,
    project_dir: PathBuf,
    mix: MixPlan,
    /// 已读到的可用前缀（去掉了就绪的空白句），都已就绪。
    segments: Vec<AssemblySegment>,
    /// 下次从这个 idx 往后读。
    next_idx: u32,
    /// idx < `next_idx` 的全部句子（含被去掉的空白句）的摘要。
    digest: AssemblyDigest,
    /// 第一句未就绪的有声句；`None` 表示读到了章末（整章就绪）。
    waiting: Option<i64>,
    /// 本流见过的句子分析：句子 id →（缓存文件路径，章采样率，分析）。
    analyses: HashMap<i64, (PathBuf, u32, SegmentAnalysis)>,
}

impl StreamSource {
    /// 读一章到第一句未就绪的有声句。章不存在时报 `Invalid`。
    pub fn load(
        project: &Project,
        chapter_id: i64,
        opts: StreamOptions,
    ) -> Result<Self, AudioError> {
        let skip = opts.skip_failed;
        let (project_dir, mix, rows) = {
            let guard = project.lock()?;
            if !guard.has_chapter(chapter_id)? {
                return Err(AudioError::Invalid {
                    message: format!("章不存在：{chapter_id}"),
                });
            }
            let mix = MixPlan::load(&guard, chapter_id)?;
            let (_, rows) =
                guard.assembly_segments_until(chapter_id, 0, &mut |s| blocks(s, skip))?;
            (guard.path().to_path_buf(), mix, rows)
        };
        let mut source = Self {
            chapter_id,
            skip_failed: skip,
            project_dir,
            mix,
            segments: Vec::new(),
            next_idx: 0,
            digest: AssemblyDigest::default(),
            waiting: None,
            analyses: HashMap::new(),
        };
        source.absorb(rows);
        Ok(source)
    }

    pub fn waiting(&self) -> Option<i64> {
        self.waiting
    }

    /// 从上次停下的地方往后读。已读部分变了（重新生成、改文字、增删句子）时重读整章，
    /// `played`（上一份计划，里面的句子都已播过）里的句子不会让播放去等它。
    /// 返回可用前缀有没有变化。
    pub fn refresh(&mut self, project: &Project, played: &Planned) -> Result<bool, AudioError> {
        let guard = project.lock()?;
        let skip = self.skip_failed;
        let (digest, rows) =
            guard.assembly_segments_until(self.chapter_id, self.next_idx, &mut |s| {
                blocks(s, skip)
            })?;
        if digest == self.digest {
            let before = (self.segments.len(), self.waiting);
            self.absorb(rows);
            return Ok((self.segments.len(), self.waiting) != before);
        }
        let (_, rows) = guard.assembly_segments_until(self.chapter_id, 0, &mut |_| false)?;
        if !self.mix.is_empty() {
            self.mix
                .follow_text(&MixPlan::load(&guard, self.chapter_id)?);
        }
        drop(guard);
        self.rebuild(rows, played);
        Ok(true)
    }

    /// 从头重建前缀。已播区（到最后一句还在的已播句为止）里的未就绪句沿用旧文件或去掉。
    fn rebuild(&mut self, rows: Vec<AssemblySegment>, played: &Planned) {
        let frozen: HashMap<i64, &std::path::Path> = played
            .segments
            .iter()
            .filter_map(|s| s.source.as_ref().map(|src| (s.id, src.path.as_path())))
            .collect();
        let played_ids: HashSet<i64> = played.segments.iter().map(|s| s.id).collect();
        let last_played = rows.iter().rposition(|s| played_ids.contains(&s.id));
        self.segments.clear();
        self.next_idx = 0;
        self.digest = AssemblyDigest::default();
        self.waiting = None;
        for (i, s) in rows.into_iter().enumerate() {
            if !blocks(&s, self.skip_failed) {
                self.take(s);
                continue;
            }
            if last_played.is_none_or(|l| i > l) {
                self.waiting = Some(s.id);
                self.next_idx = s.idx;
                return;
            }
            let substitute = frozen
                .get(&s.id)
                .filter(|p| p.is_file())
                .map(|p| AssemblySegment {
                    audio_path: Some(p.to_path_buf()),
                    ..s.clone()
                });
            self.digest = self.digest.with(&s);
            self.next_idx = s.idx + 1;
            self.segments.extend(substitute);
        }
    }

    /// 收下一句已就绪（或不需要音频）的句子。
    fn take(&mut self, s: AssemblySegment) {
        self.digest = self.digest.with(&s);
        self.next_idx = s.idx + 1;
        if kept(&s, self.skip_failed) {
            self.segments.push(s);
        }
    }

    /// 接上新读到的句子：最后一句若是未就绪的有声句，就停在它那里。
    fn absorb(&mut self, rows: Vec<AssemblySegment>) {
        self.waiting = None;
        for s in rows {
            if blocks(&s, self.skip_failed) {
                self.waiting = Some(s.id);
                self.next_idx = s.idx;
                return;
            }
            self.take(s);
        }
    }

    /// 纯人声前缀尽量直接使用原来的单声道缓存。混音另按工程采样率做一份计划。
    fn prefix_rate(&self) -> Result<u32, AudioError> {
        for s in &self.segments {
            let Some(path) = &s.audio_path else { continue };
            let source_rate = match self.analyses.get(&s.id) {
                Some((prior, _, a)) if prior == path => a.plan.source_rate,
                _ => WavSource::new(path)
                    .open()
                    .map_err(|e| AudioError::Audio {
                        segment_id: Some(s.id),
                        message: format!("第 {} 句：{e}", s.id),
                    })?
                    .sample_rate(),
            };
            if source_rate != DEFAULT_SAMPLE_RATE {
                return Ok(PROJECT_RATE);
            }
        }
        Ok(DEFAULT_SAMPLE_RATE)
    }

    /// 当前可用前缀的计划。整章就绪时走章计划缓存（与导出、时间线共用整章响度）。
    pub fn planned(&mut self) -> Result<Arc<Planned>, AudioError> {
        if self.waiting.is_none() {
            let input = ChapterInput {
                chapter_id: self.chapter_id,
                mix: self.mix.clone(),
                segments: self.segments.clone(),
                first_unready: None,
                skipped: Vec::new(),
            };
            return planned_chapter(&self.project_dir, &input);
        }
        let rate = self.prefix_rate()?;
        let analyses = &mut self.analyses;
        let mut analyzer = |seg: &Segment<WavSource>, src: &WavSource, rate: u32| {
            if let Some((path, r, a)) = analyses.get(&seg.id)
                && *path == src.path
                && *r == rate
            {
                return Ok::<_, DspError>(a.clone());
            }
            let a = cached_analysis(seg, src, rate)?;
            analyses.insert(seg.id, (src.path.clone(), rate, a.clone()));
            Ok(a)
        };
        let voice = plan_segments(&self.segments, false, Some(rate), &mut analyzer)?;
        if self.mix.is_empty() {
            return Ok(Arc::new(voice));
        }
        Ok(Arc::new(plan_mixed(
            &self.segments,
            Some(self.next_idx),
            &self.mix,
            Arc::new(voice),
            &mut analyzer,
        )?))
    }
}
