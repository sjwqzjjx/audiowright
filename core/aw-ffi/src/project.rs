// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目：打开 `.awproj`、按章分页读句子、改文字、词典。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use aw_text::Lang;

use crate::casting_types::Emotion;
use crate::errors::ProjectError;
use crate::import::ChapterKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProjectStructure {
    /// 按卷章
    Volumes,
    /// 直接按章
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SegmentKind {
    Narration,
    Dialogue,
    Heading,
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SegmentStatus {
    Pending,
    Rendering,
    Ready,
    Failed,
    Stale,
}

/// 建项目选项。`language` 为空时用预览识别出的语言（"zh" / "en"）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectCreateOptions {
    pub structure: ProjectStructure,
    pub language: Option<String>,
}

impl ProjectCreateOptions {
    pub(crate) fn to_core(&self) -> Result<aw_project::CreateOptions, ProjectError> {
        let language = match self.language.as_deref() {
            None => None,
            Some(code) => Some(Lang::from_code(code).ok_or_else(|| ProjectError::Invalid {
                message: format!("不支持的语言：{code}（只支持 zh、en）"),
            })?),
        };
        Ok(aw_project::CreateOptions {
            structure: structure_to_core(self.structure),
            language,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectSummary {
    pub path: String,
    pub title: String,
    pub author: Option<String>,
    pub language: String,
    pub structure: ProjectStructure,
    pub volume_count: u32,
    pub chapter_count: u32,
    pub segment_count: u32,
    pub char_count: u64,
}

impl From<aw_project::ProjectSummary> for ProjectSummary {
    fn from(s: aw_project::ProjectSummary) -> Self {
        Self {
            path: s.path.to_string_lossy().into_owned(),
            title: s.title,
            author: s.author,
            language: s.language.as_code().to_string(),
            structure: structure_from_core(s.structure),
            volume_count: s.volume_count,
            chapter_count: s.chapter_count,
            segment_count: s.segment_count,
            char_count: s.char_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VolumeInfo {
    pub id: i64,
    pub idx: u32,
    pub title: String,
    /// 相对项目包的路径
    pub cover_path: Option<String>,
    pub chapter_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChapterInfo {
    pub id: i64,
    pub volume_id: Option<i64>,
    pub idx: u32,
    pub title: String,
    /// 按章平铺时是“卷名 · 章名”
    pub display_title: String,
    pub kind: ChapterKind,
    pub narrate: bool,
    pub char_count: u32,
    pub est_duration_ms: u64,
    pub segment_count: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SegmentInfo {
    pub id: i64,
    pub chapter_id: i64,
    pub idx: u32,
    /// 本章段落序号：标题句 0，正文第一段 1；同一段切出的句子相同
    pub para_idx: u32,
    pub kind: SegmentKind,
    pub text_raw: String,
    pub text_spoken: String,
    pub spoken_override: bool,
    pub lang: String,
    pub pause_ms: Option<u32>,
    pub status: SegmentStatus,
    /// 说话人（角色 id）；未分配为 nil。
    pub character_id: Option<i64>,
    pub emotion: Option<Emotion>,
    /// 情绪强度 0–1。
    pub intensity: Option<f32>,
    /// 选角置信度 0–1。
    pub confidence: f32,
    /// 手动改过说话人：选角和批量改跳过它。
    pub speaker_locked: bool,
    /// 单句换声音（优先于角色和书的声音）；nil 表示没设。
    #[uniffi(default = None)]
    pub voice_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LexiconEntry {
    pub id: i64,
    pub term: String,
    pub reading: String,
}

fn structure_to_core(s: ProjectStructure) -> aw_project::Structure {
    match s {
        ProjectStructure::Volumes => aw_project::Structure::Volumes,
        ProjectStructure::Flat => aw_project::Structure::Flat,
    }
}

fn structure_from_core(s: aw_project::Structure) -> ProjectStructure {
    match s {
        aw_project::Structure::Volumes => ProjectStructure::Volumes,
        aw_project::Structure::Flat => ProjectStructure::Flat,
    }
}

fn segment(s: aw_project::SegmentInfo) -> SegmentInfo {
    use aw_project::{SegmentKind as K, SegmentStatus as S};
    SegmentInfo {
        id: s.id,
        chapter_id: s.chapter_id,
        idx: s.idx,
        para_idx: s.para_idx,
        kind: match s.kind {
            K::Narration => SegmentKind::Narration,
            K::Dialogue => SegmentKind::Dialogue,
            K::Heading => SegmentKind::Heading,
            K::Pause => SegmentKind::Pause,
        },
        text_raw: s.text_raw,
        text_spoken: s.text_spoken,
        spoken_override: s.spoken_override,
        lang: s.lang.as_code().to_string(),
        pause_ms: s.pause_ms,
        status: match s.status {
            S::Pending => SegmentStatus::Pending,
            S::Rendering => SegmentStatus::Rendering,
            S::Ready => SegmentStatus::Ready,
            S::Failed => SegmentStatus::Failed,
            S::Stale => SegmentStatus::Stale,
        },
        character_id: s.character_id,
        emotion: s.emotion.map(Into::into),
        intensity: s.intensity,
        confidence: s.confidence,
        speaker_locked: s.speaker_locked,
        voice_override: s.voice_override,
    }
}

fn chapter(c: aw_project::ChapterInfo) -> ChapterInfo {
    ChapterInfo {
        id: c.id,
        volume_id: c.volume_id,
        idx: c.idx,
        title: c.title,
        display_title: c.display_title,
        kind: match c.kind {
            aw_project::ChapterKind::Body => ChapterKind::Body,
            aw_project::ChapterKind::Front => ChapterKind::Front,
            aw_project::ChapterKind::Back => ChapterKind::Back,
        },
        narrate: c.narrate,
        char_count: c.char_count,
        est_duration_ms: c.est_duration_ms,
        segment_count: c.segment_count,
    }
}

/// 一个打开的项目。所有方法都是同步的数据库读写，大多在毫秒级。
#[derive(uniffi::Object)]
pub struct Project {
    inner: Mutex<aw_project::Project>,
    /// 项目包路径（不变），取它不用拿锁。
    dir: PathBuf,
}

impl Project {
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, aw_project::Project>, ProjectError> {
        self.inner
            .lock()
            .map_err(|_| ProjectError::internal("项目状态损坏"))
    }

    /// 项目包路径（渲染器用它打开自己的写连接）。
    pub(crate) fn path(&self) -> Result<PathBuf, ProjectError> {
        Ok(self.dir.clone())
    }

    /// 另开一条只读连接，给导出这类长时间读取用，不占界面共用的这把锁。
    pub(crate) fn open_reader(&self) -> Result<aw_project::Project, ProjectError> {
        Ok(aw_project::Project::open_read_only(&self.dir)?)
    }
}

#[uniffi::export]
impl Project {
    /// 打开项目。外置盘没挂载、没有权限、版本太新都有各自的错误。
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, ProjectError> {
        let inner = aw_project::Project::open(&PathBuf::from(path))?;
        let dir = inner.path().to_path_buf();
        Ok(Arc::new(Self {
            inner: Mutex::new(inner),
            dir,
        }))
    }

    pub fn summary(&self) -> Result<ProjectSummary, ProjectError> {
        Ok(self.lock()?.summary()?.into())
    }

    pub fn volumes(&self) -> Result<Vec<VolumeInfo>, ProjectError> {
        Ok(self
            .lock()?
            .volumes()?
            .into_iter()
            .map(|v| VolumeInfo {
                id: v.id,
                idx: v.idx,
                title: v.title,
                cover_path: v.cover_path,
                chapter_count: v.chapter_count,
            })
            .collect())
    }

    pub fn chapters(&self) -> Result<Vec<ChapterInfo>, ProjectError> {
        Ok(self.lock()?.chapters()?.into_iter().map(chapter).collect())
    }

    /// 按章分页读句子。
    pub fn segments(
        &self,
        chapter_id: i64,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<SegmentInfo>, ProjectError> {
        Ok(self
            .lock()?
            .segments(chapter_id, offset, limit)?
            .into_iter()
            .map(segment)
            .collect())
    }

    pub fn segment(&self, id: i64) -> Result<SegmentInfo, ProjectError> {
        Ok(segment(self.lock()?.segment(id)?))
    }

    /// 改一句的原文；重新分出多句时返回所有新句。
    pub fn update_segment_text(
        &self,
        id: i64,
        new_raw: String,
    ) -> Result<Vec<SegmentInfo>, ProjectError> {
        Ok(self
            .lock()?
            .update_segment_text(id, &new_raw)?
            .into_iter()
            .map(segment)
            .collect())
    }

    /// 人工覆盖朗读文本。
    pub fn set_spoken_text(&self, id: i64, text: String) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_spoken_text(id, &text)?)
    }

    pub fn set_structure(&self, structure: ProjectStructure) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_structure(structure_to_core(structure))?)
    }

    pub fn set_chapter_narrate(&self, chapter_id: i64, narrate: bool) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_chapter_narrate(chapter_id, narrate)?)
    }

    pub fn lexicon_list(&self) -> Result<Vec<LexiconEntry>, ProjectError> {
        Ok(self
            .lock()?
            .lexicon_list()?
            .into_iter()
            .map(|e| LexiconEntry {
                id: e.id,
                term: e.term,
                reading: e.reading,
            })
            .collect())
    }

    /// 返回朗读文本因此改变的句数。
    pub fn lexicon_add(&self, term: String, reading: String) -> Result<u32, ProjectError> {
        Ok(self.lock()?.lexicon_add(&term, &reading)?)
    }

    pub fn lexicon_update(
        &self,
        id: i64,
        term: String,
        reading: String,
    ) -> Result<u32, ProjectError> {
        Ok(self.lock()?.lexicon_update(id, &term, &reading)?)
    }

    pub fn lexicon_remove(&self, id: i64) -> Result<u32, ProjectError> {
        Ok(self.lock()?.lexicon_remove(id)?)
    }
}
