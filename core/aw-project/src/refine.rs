// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 朗读稿的优先级为人工覆盖、角色同词读法、书级读法。表演幅度作用于原始情绪强度。
use crate::{Project, ProjectError, SegmentKind, intensity_tier};
use aw_text::Lexicon;
use rusqlite::{Transaction, params};
use std::collections::HashMap;

pub struct ReadingRule {
    pub term: String,
    pub reading: String,
    pub character_id: Option<i64>,
}
#[derive(Clone, Copy, Debug)]
pub enum Performance {
    Restrained,
    Natural,
    Dramatic,
}
impl Performance {
    fn as_str(self) -> &'static str {
        match self {
            Self::Restrained => "restrained",
            Self::Natural => "natural",
            Self::Dramatic => "dramatic",
        }
    }
}
pub(crate) fn effective(mode: &str, base: f32) -> f32 {
    match mode {
        "restrained" => base * 0.55,
        "dramatic" => (base * 1.45).min(1.0),
        _ => base,
    }
}
impl Project {
    pub fn reading_rules(&self) -> Result<Vec<ReadingRule>, ProjectError> {
        let mut stmt=self.conn.prepare("SELECT term,reading,NULL FROM lexicon WHERE book_id=?1 UNION ALL SELECT term,reading,character_id FROM voice_rule ORDER BY 1")?;
        Ok(stmt
            .query_map([self.book_id], |r| {
                Ok(ReadingRule {
                    term: r.get(0)?,
                    reading: r.get(1)?,
                    character_id: r.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }
    pub(crate) fn role_lexicons(&self) -> Result<HashMap<i64, Lexicon>, ProjectError> {
        let mut by_role = HashMap::<i64, Vec<(String, String)>>::new();
        let mut general = Vec::new();
        for r in self.reading_rules()? {
            let pair = (r.term, r.reading);
            if let Some(role) = r.character_id {
                by_role.entry(role).or_default().push(pair)
            } else {
                general.push(pair)
            }
        }
        Ok(by_role
            .into_iter()
            .map(|(id, mut entries)| {
                entries.extend(general.iter().cloned());
                (id, Lexicon::new(entries))
            })
            .collect())
    }
    pub(crate) fn lexicon_for(&self, role: Option<i64>) -> Result<Lexicon, ProjectError> {
        if let Some(id) = role
            && let Some(lex) = self.role_lexicons()?.remove(&id)
        {
            return Ok(lex);
        }
        self.load_lexicon()
    }
    pub(crate) fn refresh_readings(
        &self,
        tx: &Transaction<'_>,
        ids: &[i64],
    ) -> Result<(), ProjectError> {
        let roles = self.role_lexicons()?;
        if roles.is_empty() {
            return Ok(());
        }
        let general = self.load_lexicon()?;
        let mut update=tx.prepare_cached("UPDATE segment SET text_spoken=?1,rev=rev+1,status='Stale' WHERE id=?2 AND text_spoken<>?1")?;
        for &id in ids {
            if !tx
                .prepare_cached(
                    "SELECT 1 FROM segment WHERE id=?1 AND spoken_override=0 AND kind<>'Pause'",
                )?
                .exists([id])?
            {
                continue;
            }
            let seg = self.segment(id)?;
            let lex = seg
                .character_id
                .and_then(|r| roles.get(&r))
                .unwrap_or(&general);
            let spoken = crate::segments::spoken_for(seg.kind, &seg.text_raw, seg.lang, lex);
            update.execute(params![spoken, id])?;
        }
        Ok(())
    }
    /// 预览在同一写路径上运行后回滚，避免按子串计数把覆盖句和长词误算在内。
    pub fn change_reading(
        &self,
        role: Option<i64>,
        term: &str,
        reading: Option<&str>,
        preview: bool,
        revision: Option<i64>,
    ) -> Result<u32, ProjectError> {
        let term = term.trim();
        if term.is_empty()
            || term.chars().count() > 128
            || reading.is_some_and(|r| r.chars().count() > 512)
        {
            return Err(ProjectError::Invalid(
                "原词需要 1–128 个字，读法最多 512 个字".into(),
            ));
        }
        let tx = self.edit("修改发音词典")?;
        if let Some(revision) = revision
            && self.edit_revision()? != revision
        {
            return Err(ProjectError::Invalid("预览后工程有变化，请重新预览".into()));
        }
        let (table, key, id) = if let Some(id) = role {
            if !tx
                .prepare("SELECT 1 FROM character WHERE id=?1 AND book_id=?2")?
                .exists(params![id, self.book_id])?
            {
                return Err(ProjectError::Invalid("角色不存在".into()));
            }
            ("voice_rule", "character_id", id)
        } else {
            ("lexicon", "book_id", self.book_id)
        };
        if let Some(value) = reading {
            tx.execute(&format!("INSERT INTO {table}({key},term,reading) VALUES(?1,?2,?3) ON CONFLICT({key},term) DO UPDATE SET reading=excluded.reading"),params![id,term,value])?;
        } else {
            tx.execute(
                &format!("DELETE FROM {table} WHERE {key}=?1 AND term=?2"),
                params![id, term],
            )?;
        }
        let count = self.recompute_in(&tx, Some(&[term]))?;
        if !preview {
            tx.commit()?;
        }
        Ok(count)
    }
    pub fn reset_spoken(&self, id: i64) -> Result<(), ProjectError> {
        let tx = self.edit("恢复朗读稿")?;
        let s = self.segment(id)?;
        let text = crate::segments::spoken_for(
            s.kind,
            &s.text_raw,
            s.lang,
            &self.lexicon_for(s.character_id)?,
        );
        tx.execute(
            "UPDATE segment SET spoken_override=0,text_spoken=?2,rev=rev+(text_spoken<>?2),
            status=CASE WHEN text_spoken<>?2 THEN 'Stale' ELSE status END WHERE id=?1",
            params![id, text],
        )?;
        tx.commit()
    }
    /// 两个端点都在同一章内，角色为空时处理整个选区。
    pub fn set_performance(
        &self,
        first: i64,
        last: i64,
        role: Option<i64>,
        mode: Performance,
    ) -> Result<u32, ProjectError> {
        let tx = self.edit("调整表演幅度")?;
        let (ch, lo, hi) = self.selection(first, last)?;
        let mut count = 0;
        {
            let mut query=tx.prepare("SELECT id,coalesce(base_intensity,intensity),intensity,emotion FROM segment
              WHERE chapter_id=?1 AND idx BETWEEN ?2 AND ?3 AND kind='Dialogue' AND (?4 IS NULL OR character_id=?4)")?;
            let mut rows = query.query(params![ch, lo, hi, role])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let base: Option<f32> = row.get(1)?;
                let old: Option<f32> = row.get(2)?;
                let emotion: Option<String> = row.get(3)?;
                let new = base.map(|b| effective(mode.as_str(), b));
                let dirty = emotion.is_some_and(|e| !e.eq_ignore_ascii_case("neutral"))
                    && old.map(intensity_tier) != new.map(intensity_tier);
                tx.execute(
                    "UPDATE segment SET performance=?1,base_intensity=?2,intensity=?3,rev=rev+?4,
                    status=CASE WHEN ?4 THEN 'Stale' ELSE status END WHERE id=?5",
                    params![mode.as_str(), base, new, dirty, id],
                )?;
                count += u32::from(dirty);
            }
        }
        tx.commit()?;
        Ok(count)
    }
    pub(crate) fn selection(&self, first: i64, last: i64) -> Result<(i64, u32, u32), ProjectError> {
        let (a, b) = (self.segment(first)?, self.segment(last)?);
        if a.chapter_id != b.chapter_id || a.idx > b.idx {
            return Err(ProjectError::Invalid(
                "请按先后顺序选择同一章中的两句".into(),
            ));
        }
        Ok((a.chapter_id, a.idx, b.idx))
    }
    pub fn swap_speakers(
        &self,
        first: i64,
        last: i64,
        a: i64,
        b: i64,
        preview: bool,
        revision: Option<i64>,
    ) -> Result<u32, ProjectError> {
        let tx = self.edit("互换说话人")?;
        if let Some(revision) = revision
            && self.edit_revision()? != revision
        {
            return Err(ProjectError::Invalid("预览后工程有变化，请重新预览".into()));
        }
        let (ch, lo, hi) = self.selection(first, last)?;
        if tx.query_row(
            "SELECT count(*) FROM character WHERE id IN (?1,?2) AND book_id=?3",
            params![a, b, self.book_id],
            |r| r.get::<_, u32>(0),
        )? != 2
        {
            return Err(ProjectError::Invalid("请选择两位不同的角色".into()));
        }
        let ids=tx.prepare("SELECT id FROM segment WHERE chapter_id=?1 AND idx BETWEEN ?2 AND ?3 AND speaker_locked=0 AND kind='Dialogue' AND character_id IN (?4,?5)")?.query_map(params![ch,lo,hi,a,b],|r|r.get::<_,i64>(0))?.collect::<Result<Vec<_>,_>>()?;
        if !preview {
            for &id in &ids {
                tx.prepare_cached("UPDATE segment SET character_id=CASE WHEN character_id=?1 THEN ?2 ELSE ?1 END,
                    speaker_locked=1,speaker_source='manual',confidence=1,status='Stale',rev=rev+1 WHERE id=?3")?.execute(params![a,b,id])?;
            }
            self.refresh_readings(&tx, &ids)?;
            crate::characters::refresh_line_counts(&tx, self.book_id)?;
            tx.commit()?;
        }
        Ok(crate::characters::count(ids.len()))
    }
    pub fn set_edit_locks(
        &self,
        id: i64,
        speaker: bool,
        emotion: bool,
    ) -> Result<(), ProjectError> {
        let tx = self.edit("修改锁定")?;
        if self.segment(id)?.kind != SegmentKind::Dialogue {
            return Err(ProjectError::Invalid("请先选择台词".into()));
        }
        // 新锁定的一项来源记为人工（与“指定说话人”“调整情绪”一致）；解锁不改来源
        tx.execute(
            "UPDATE segment SET \
             speaker_source=CASE WHEN ?1 AND NOT speaker_locked THEN 'manual' ELSE speaker_source END, \
             emotion_source=CASE WHEN ?2 AND NOT emotion_locked THEN 'manual' ELSE emotion_source END, \
             speaker_locked=?1,emotion_locked=?2 WHERE id=?3",
            params![speaker, emotion, id],
        )?;
        tx.commit()
    }
}
