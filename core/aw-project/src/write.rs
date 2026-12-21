// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 写接口：改一句的文字、人工覆盖朗读文本、书的结构、章是否朗读。
//! 所有改动内容的写操作都把受影响句子置为 Stale 并把 rev + 1（正在合成的旧结果回来时会被丢弃）。

use aw_import::est_duration_ms;
use aw_text::Lang;
use rusqlite::{Transaction, TransactionBehavior, params};

use crate::casting_store::invalidate_if_affected;
use crate::create::{insert_segments, now_secs};
use crate::read::SegmentInfo;
use crate::segments::{self, NewSegment};
use crate::{Project, ProjectError, SegmentKind, SegmentStatus, Structure};

const QUOTES: &[char] = &['“', '”', '「', '」', '『', '』', '‘', '’', '"', '\''];

impl Project {
    /// 改一句的原文并重新规范化。重新分出多句时把这一句替换成多句、重新编号本章（一个事务）；
    /// 新句继承原句的段落序号、说话人、说话人锁定、情绪与强度。返回新句子。
    pub fn update_segment_text(
        &self,
        id: i64,
        new_raw: &str,
    ) -> Result<Vec<SegmentInfo>, ProjectError> {
        let text = new_raw.trim();
        if text.is_empty() {
            return Err(ProjectError::Invalid(
                "文字不能为空；不想朗读这一句可以把朗读文本改成空".into(),
            ));
        }
        // 先取写锁再读旧句，避免与另一连接的审核应用交错，丢失刚保存的人工选择。
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let old = self.segment(id)?;
        let character = old.character_id;
        let new = self.resegment(&old, text)?;
        let n = u32::try_from(new.len()).unwrap_or(u32::MAX);
        // 新句的 rev 取删除前全表最大值 + 1：SQLite 可能把删掉的最大 id 复用给新句，
        // rev 不同才能让渲染器认出旧请求的结果已经作废
        let next_rev: i64 =
            tx.query_row("SELECT COALESCE(MAX(rev), 0) + 1 FROM segment", [], |r| {
                r.get(0)
            })?;
        tx.execute("DELETE FROM segment WHERE id = ?1", [id])?;
        // 即便文字相同，删句重建也会改变选角计划引用的句子 ID。
        if old.kind != SegmentKind::Heading {
            invalidate_if_affected(&tx, old.chapter_id, false)?;
        }
        if n > 1 {
            tx.execute(
                "UPDATE segment SET idx = idx + ?1 WHERE chapter_id = ?2 AND idx > ?3",
                params![n - 1, old.chapter_id, old.idx],
            )?;
        }
        insert_segments(
            &tx,
            old.chapter_id,
            old.idx,
            character,
            SegmentStatus::Stale,
            &new,
        )?;
        tx.execute(
            "UPDATE segment SET rev = ?1 WHERE chapter_id = ?2 AND idx >= ?3 AND idx < ?4",
            params![next_rev, old.chapter_id, old.idx, old.idx + n],
        )?;
        // 人工锁定、单句声音、情绪与选角置信度随文字一起继承。
        tx.execute(
            "UPDATE segment SET speaker_locked = ?1, emotion = ?2, intensity = ?3, confidence = ?4, voice_override = ?8 \
             WHERE chapter_id = ?5 AND idx >= ?6 AND idx < ?7 AND kind IN ('Narration', 'Dialogue')",
            params![
                old.speaker_locked,
                old.emotion.map(|e| e.as_str()),
                old.intensity.map(f64::from),
                f64::from(old.confidence),
                old.chapter_id,
                old.idx,
                old.idx + n,
                old.voice_override
            ],
        )?;
        if old.kind == SegmentKind::Heading {
            tx.execute(
                "UPDATE chapter SET title = ?1 WHERE id = ?2",
                params![text, old.chapter_id],
            )?;
        }
        refresh_chapter_stats(&tx, old.chapter_id)?;
        touch(&tx, self.book_id)?;
        tx.commit()?;
        let mut out = self.segments(old.chapter_id, old.idx, n)?;
        out.truncate(new.len());
        Ok(out)
    }

    fn resegment(&self, old: &SegmentInfo, text: &str) -> Result<Vec<NewSegment>, ProjectError> {
        let lexicon = self.load_lexicon()?;
        if old.kind == SegmentKind::Heading {
            return Ok(vec![segments::heading(text, old.lang, &lexicon)]);
        }
        let mut new = segments::paragraph(text, old.para_idx, old.lang, &lexicon);
        if new.is_empty() {
            return Err(ProjectError::Invalid("文字里没有可以朗读的内容".into()));
        }
        // 没有引号时沿用原句的旁白 / 对话类型（对话中间的一句本身不带引号）。
        // 原句是停顿时不继承：否则新句子会变成“有朗读文本却没有 pause_ms 的停顿”。
        let inherit = matches!(old.kind, SegmentKind::Narration | SegmentKind::Dialogue);
        if inherit && !text.contains(QUOTES) {
            for s in new.iter_mut().filter(|s| s.kind != SegmentKind::Pause) {
                s.kind = old.kind;
            }
        }
        Ok(new)
    }

    /// 人工覆盖朗读文本。之后规范化重算会跳过这一句。
    pub fn set_spoken_text(&self, id: i64, text: &str) -> Result<(), ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET text_spoken = ?1, spoken_override = 1, status = ?2, rev = rev + 1 \
             WHERE id = ?3",
            params![text, SegmentStatus::Stale.as_str(), id],
        )?;
        ensure_found(n)
    }

    pub fn set_structure(&self, structure: Structure) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE book SET structure = ?1, updated_at = ?2 WHERE id = ?3",
            params![structure.as_str(), now_secs(), self.book_id],
        )?;
        Ok(())
    }

    /// 朗读范围变化使相关选角计划失效，不改句子内容，所以不置 Stale。
    pub fn set_chapter_narrate(&self, chapter_id: i64, narrate: bool) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE chapter SET narrate = ?1 WHERE id = ?2 AND book_id = ?3 AND narrate <> ?1",
            params![narrate, chapter_id, self.book_id],
        )?;
        if n > 0 {
            invalidate_if_affected(&tx, chapter_id, true)?;
        } else if !self.has_chapter(chapter_id)? {
            return ensure_found(0);
        }
        tx.commit()?;
        Ok(())
    }
}

fn ensure_found(rows: usize) -> Result<(), ProjectError> {
    if rows == 0 {
        Err(ProjectError::Invalid("找不到对应的记录".into()))
    } else {
        Ok(())
    }
}

pub(crate) fn touch(tx: &Transaction<'_>, book_id: i64) -> Result<(), ProjectError> {
    tx.execute(
        "UPDATE book SET updated_at = ?1 WHERE id = ?2",
        params![now_secs(), book_id],
    )?;
    Ok(())
}

/// 按句子原文重算章的字数和预计时长（不算标题句和停顿句）。
fn refresh_chapter_stats(tx: &Transaction<'_>, chapter_id: i64) -> Result<(), ProjectError> {
    let mut stmt = tx.prepare_cached(
        "SELECT text_raw, lang FROM segment WHERE chapter_id = ?1 AND kind NOT IN ('Heading', 'Pause')",
    )?;
    let rows = stmt.query_map([chapter_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let (mut chars, mut ms) = (0u64, 0u64);
    for row in rows {
        let (raw, lang) = row?;
        chars += raw.chars().filter(|c| !c.is_whitespace()).count() as u64;
        ms += est_duration_ms(&raw, Lang::from_code(&lang).unwrap_or(Lang::Zh));
    }
    tx.execute(
        "UPDATE chapter SET char_count = ?1, est_duration_ms = ?2 WHERE id = ?3",
        params![
            i64::try_from(chars).unwrap_or(i64::MAX),
            i64::try_from(ms).unwrap_or(i64::MAX),
            chapter_id
        ],
    )?;
    Ok(())
}
