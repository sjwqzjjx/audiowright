// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 读接口：书、卷、章（不带句子）、按章分页读句子。

use aw_text::Lang;
use rusqlite::{Row, params};

use crate::{
    ChapterKind, Emotion, Project, ProjectError, ProjectSummary, SegmentKind, SegmentStatus,
    Structure,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookInfo {
    pub title: String,
    pub author: Option<String>,
    pub language: Lang,
    pub structure: Structure,
    pub cover_path: Option<String>,
    pub source_path: String,
    pub normalizer_version: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub id: i64,
    pub idx: u32,
    pub title: String,
    pub cover_path: Option<String>,
    pub chapter_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterInfo {
    pub id: i64,
    pub volume_id: Option<i64>,
    pub idx: u32,
    /// 原书标题（可能重复）。
    pub title: String,
    /// 界面显示的标题：按章平铺（Flat）时是“卷名 · 章名”，否则同 `title`。
    pub display_title: String,
    pub kind: ChapterKind,
    pub narrate: bool,
    pub char_count: u32,
    pub est_duration_ms: u64,
    pub segment_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SegmentInfo {
    pub id: i64,
    pub chapter_id: i64,
    pub idx: u32,
    /// 本章里的段落序号：标题句为 0，正文第一段为 1。
    pub para_idx: u32,
    pub kind: SegmentKind,
    pub text_raw: String,
    pub text_spoken: String,
    pub spoken_override: bool,
    pub lang: Lang,
    pub pause_ms: Option<u32>,
    pub status: SegmentStatus,
    /// 说话人（新建项目时所有句子都是旁白角色）。
    pub character_id: Option<i64>,
    /// 台词的情绪；没选角过为空（按平静）。
    pub emotion: Option<Emotion>,
    /// 情绪强度 0–1；没选角过为空。
    pub intensity: Option<f32>,
    /// 说话人判断的置信度；低于 0.8 界面标黄。
    pub confidence: f32,
    /// 用户手动改过说话人：选角和批量改都跳过它。
    pub speaker_locked: bool,
    /// 单句换声音（最优先于角色和书的声音）。
    pub voice_override: Option<String>,
}

const SEGMENT_COLUMNS: &str = "id, chapter_id, idx, para_idx, kind, text_raw, text_spoken, \
     spoken_override, lang, pause_ms, status, character_id, emotion, intensity, confidence, \
     speaker_locked, voice_override";

type RawSegment = (SegmentInfo, String, String, String, Option<String>);

fn segment_from_row(r: &Row<'_>) -> rusqlite::Result<RawSegment> {
    let kind: String = r.get(4)?;
    let lang: String = r.get(8)?;
    let status: String = r.get(10)?;
    let info = SegmentInfo {
        id: r.get(0)?,
        chapter_id: r.get(1)?,
        idx: r.get(2)?,
        para_idx: r.get(3)?,
        kind: SegmentKind::Narration,
        text_raw: r.get(5)?,
        text_spoken: r.get(6)?,
        spoken_override: r.get(7)?,
        lang: Lang::Zh,
        pause_ms: r.get(9)?,
        status: SegmentStatus::Pending,
        character_id: r.get(11)?,
        emotion: None,
        intensity: r.get::<_, Option<f64>>(13)?.map(|v| v as f32),
        confidence: r.get::<_, f64>(14)? as f32,
        speaker_locked: r.get(15)?,
        voice_override: r.get(16)?,
    };
    Ok((info, kind, lang, status, r.get(12)?))
}

fn finish_segment(
    (info, kind, lang, status, emotion): RawSegment,
) -> Result<SegmentInfo, ProjectError> {
    Ok(SegmentInfo {
        emotion: emotion.as_deref().map(Emotion::parse).transpose()?,
        kind: SegmentKind::parse(&kind)?,
        lang: Lang::from_code(&lang).unwrap_or(Lang::Zh),
        status: SegmentStatus::parse(&status)?,
        ..info
    })
}

impl Project {
    pub fn book(&self) -> Result<BookInfo, ProjectError> {
        let row = self.conn.query_row(
            "SELECT title, author, language, structure, cover_path, source_path, \
             normalizer_version, created_at, updated_at FROM book WHERE id = ?1",
            [self.book_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, u32>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            },
        )?;
        Ok(BookInfo {
            title: row.0,
            author: row.1,
            language: Lang::from_code(&row.2).unwrap_or(Lang::Zh),
            structure: Structure::parse(&row.3)?,
            cover_path: row.4,
            source_path: row.5,
            normalizer_version: row.6,
            created_at: row.7,
            updated_at: row.8,
        })
    }

    pub fn volumes(&self) -> Result<Vec<VolumeInfo>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT v.id, v.idx, v.title, v.cover_path, \
             (SELECT COUNT(*) FROM chapter c WHERE c.volume_id = v.id) \
             FROM volume v WHERE v.book_id = ?1 ORDER BY v.idx",
        )?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok(VolumeInfo {
                id: r.get(0)?,
                idx: r.get(1)?,
                title: r.get(2)?,
                cover_path: r.get(3)?,
                chapter_count: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 全书的章（不带句子），按全书编号排序。
    pub fn chapters(&self) -> Result<Vec<ChapterInfo>, ProjectError> {
        let flat = self.book()?.structure == Structure::Flat;
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.volume_id, c.idx, c.title, c.kind, c.narrate, c.char_count, \
             c.est_duration_ms, v.title, (SELECT COUNT(*) FROM segment s WHERE s.chapter_id = c.id) \
             FROM chapter c LEFT JOIN volume v ON v.id = c.volume_id \
             WHERE c.book_id = ?1 ORDER BY c.idx",
        )?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, u32>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, u32>(9)?,
            ))
        })?;
        rows.map(|row| {
            let (id, volume_id, idx, title, kind, narrate, chars, ms, vol, count) = row?;
            let display_title = match (flat, vol) {
                (true, Some(v)) => format!("{v} · {title}"),
                _ => title.clone(),
            };
            Ok(ChapterInfo {
                id,
                volume_id,
                idx,
                title,
                display_title,
                kind: ChapterKind::parse(&kind)?,
                narrate,
                char_count: chars,
                est_duration_ms: u64::try_from(ms).unwrap_or(0),
                segment_count: count,
            })
        })
        .collect()
    }

    /// 按章分页读句子。
    pub fn segments(
        &self,
        chapter_id: i64,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<SegmentInfo>, ProjectError> {
        let sql = format!(
            "SELECT {SEGMENT_COLUMNS} FROM segment WHERE chapter_id = ?1 ORDER BY idx LIMIT ?2 OFFSET ?3"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![chapter_id, limit, offset], segment_from_row)?;
        rows.map(|r| finish_segment(r?)).collect()
    }

    pub fn segment(&self, id: i64) -> Result<SegmentInfo, ProjectError> {
        let sql = format!("SELECT {SEGMENT_COLUMNS} FROM segment WHERE id = ?1");
        let row = self.conn.query_row(&sql, [id], segment_from_row)?;
        finish_segment(row)
    }

    pub fn summary(&self) -> Result<ProjectSummary, ProjectError> {
        let book = self.book()?;
        let chapters = self.chapters()?;
        let count = |sql: &str| -> Result<u32, ProjectError> {
            Ok(self.conn.query_row(sql, [self.book_id], |r| r.get(0))?)
        };
        Ok(ProjectSummary {
            path: self.path.clone(),
            title: book.title,
            author: book.author,
            language: book.language,
            structure: book.structure,
            volume_count: count("SELECT COUNT(*) FROM volume WHERE book_id = ?1")?,
            chapter_count: u32::try_from(chapters.len()).unwrap_or(u32::MAX),
            segment_count: count(
                "SELECT COUNT(*) FROM segment s JOIN chapter c ON c.id = s.chapter_id WHERE c.book_id = ?1",
            )?,
            char_count: chapters.iter().map(|c| u64::from(c.char_count)).sum(),
        })
    }
}
