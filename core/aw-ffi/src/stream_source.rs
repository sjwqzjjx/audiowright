// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 播放流这一侧的章输入：只读到第一句未就绪的有声句为止，之后从那里增量往后读。
//!
//! 每次恢复只读新就绪的句子（外加一条聚合 SQL 核对已读部分有没有变），句子分析按句子 id
//! 记在本流里（未命中再查全局缓存），重做计划不读旧句子的音频。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use aw_dsp::{DspError, Segment, SegmentAnalysis, WavSource};
use aw_project::{AssemblyDigest, AssemblySegment};

use crate::assemble::{
    ChapterInput, Planned, cached_analysis, kept, plan_segments, planned_chapter, unready,
};
use crate::audio_errors::AudioError;
use crate::project::Project;

pub(crate) struct StreamSource {
    chapter_id: i64,
    project_dir: PathBuf,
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
    pub fn load(project: &Project, chapter_id: i64) -> Result<Self, AudioError> {
        let project_dir = {
            let guard = project.lock()?;
            if !guard.chapters()?.iter().any(|c| c.id == chapter_id) {
                return Err(AudioError::Invalid {
                    message: format!("章不存在：{chapter_id}"),
                });
            }
            guard.path().to_path_buf()
        };
        let mut source = Self {
            chapter_id,
            project_dir,
            segments: Vec::new(),
            next_idx: 0,
            digest: AssemblyDigest::default(),
            waiting: None,
            analyses: HashMap::new(),
        };
        source.refresh(project)?;
        Ok(source)
    }

    pub fn waiting(&self) -> Option<i64> {
        self.waiting
    }

    /// 从上次停下的地方往后读。已读部分变了（重新生成、改文字、增删句子）时从头重读。
    /// 返回可用前缀有没有变化。
    pub fn refresh(&mut self, project: &Project) -> Result<bool, AudioError> {
        let guard = project.lock()?;
        let (digest, rows) =
            guard.assembly_segments_until(self.chapter_id, self.next_idx, &mut |s| {
                kept(s) && unready(s)
            })?;
        if digest == self.digest {
            let before = (self.segments.len(), self.waiting);
            self.absorb(rows);
            return Ok((self.segments.len(), self.waiting) != before);
        }
        let (_, rows) =
            guard.assembly_segments_until(self.chapter_id, 0, &mut |s| kept(s) && unready(s))?;
        self.segments.clear();
        self.next_idx = 0;
        self.digest = AssemblyDigest::default();
        self.absorb(rows);
        Ok(true)
    }

    /// 接上新读到的句子：最后一句若是未就绪的有声句，就停在它那里。
    fn absorb(&mut self, rows: Vec<AssemblySegment>) {
        self.waiting = None;
        for s in rows {
            if kept(&s) && unready(&s) {
                self.waiting = Some(s.id);
                self.next_idx = s.idx;
                return;
            }
            self.digest = self.digest.with(&s);
            self.next_idx = s.idx + 1;
            if kept(&s) {
                self.segments.push(s);
            }
        }
    }

    /// 当前可用前缀的计划。整章就绪时走章计划缓存（与导出、时间线共用整章响度）。
    pub fn planned(&mut self) -> Result<Arc<Planned>, AudioError> {
        if self.waiting.is_none() {
            let input = ChapterInput {
                chapter_id: self.chapter_id,
                segments: self.segments.clone(),
                first_unready: None,
            };
            return planned_chapter(&self.project_dir, &input);
        }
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
        Ok(Arc::new(plan_segments(
            &self.segments,
            false,
            &mut analyzer,
        )?))
    }
}
