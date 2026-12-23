// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 场景边界与范围标记都跟随永久句子身份。删除场景首句时，边界移到该场景剩下的第一句；
//! 其余情形保留悬空标记，不按行号猜位置。
use crate::casting_store::{ChapterChange, note_chapter_change};
use crate::{Project, ProjectError, SegmentKind, SegmentStatus};
use rusqlite::{Transaction, params};

pub struct Scene {
    pub id: i64,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub place: String,
    pub moment: String,
    pub people: String,
    pub locked: bool,
}
pub struct Anchor {
    pub id: i64,
    pub name: String,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub start_offset: Option<u32>,
    pub end_offset: Option<u32>,
    pub degraded: bool,
}
pub(crate) fn remap(
    tx: &Transaction<'_>,
    old: &str,
    first: &str,
    last: &str,
) -> Result<(), ProjectError> {
    tx.execute(
        "UPDATE mix_event SET
        start_uid=CASE WHEN start_uid=?1 THEN ?2 ELSE start_uid END,
        end_uid=CASE WHEN end_uid=?1 THEN ?3 ELSE end_uid END
        WHERE start_uid=?1 OR end_uid=?1",
        params![old, first, last],
    )?;
    tx.execute("UPDATE anchor SET
        degraded=degraded OR (start_uid=?1 AND start_offset IS NOT NULL) OR (end_uid=?1 AND end_offset IS NOT NULL),
        start_offset=CASE WHEN start_uid=?1 THEN NULL ELSE start_offset END,
        end_offset=CASE WHEN end_uid=?1 THEN NULL ELSE end_offset END,
        start_uid=CASE WHEN start_uid=?1 THEN ?2 ELSE start_uid END,
        end_uid=CASE WHEN end_uid=?1 THEN ?3 ELSE end_uid END
        WHERE start_uid=?1 OR end_uid=?1",params![old,first,last])?;
    Ok(())
}
impl Project {
    pub fn scene_boundaries(&self, ch: i64) -> Result<Vec<i64>, ProjectError> {
        Ok(self.conn.prepare("SELECT s.id FROM scene c JOIN segment s ON c.start_uid=s.text_uid WHERE c.chapter_id=?1 ORDER BY s.idx")?
          .query_map([ch],|r|r.get(0))?.collect::<Result<_,_>>()?)
    }
    pub fn scenes(&self, ch: i64) -> Result<Vec<Scene>, ProjectError> {
        let mut stmt=self.conn.prepare("SELECT c.id,s.id,s.idx,c.place,c.moment,c.people,c.locked FROM scene c LEFT JOIN segment s ON c.start_uid=s.text_uid WHERE c.chapter_id=?1 ORDER BY s.idx IS NULL,s.idx")?;
        let mut items = stmt
            .query_map([ch], |r| {
                Ok((
                    r.get::<_, Option<u32>>(2)?,
                    Scene {
                        id: r.get(0)?,
                        start: r.get(1)?,
                        end: None,
                        place: r.get(3)?,
                        moment: r.get(4)?,
                        people: r.get(5)?,
                        locked: r.get(6)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut end = self.conn.query_row(
            "SELECT max(idx) FROM segment WHERE chapter_id=?1",
            [ch],
            |r| r.get::<_, Option<u32>>(0),
        )?;
        for (idx, scene) in items.iter_mut().rev() {
            if let Some(idx) = idx {
                if let Some(i) = end {
                    scene.end = self.segment_id_at(ch, i)?;
                }
                end = idx.checked_sub(1);
            }
        }
        Ok(items.into_iter().map(|(_, s)| s).collect())
    }
    pub fn scene_candidates(&self, ch: i64) -> Result<Vec<i64>, ProjectError> {
        Ok(self
            .segments(ch, 0, u32::MAX)?
            .into_iter()
            .filter(|s| {
                let text = s.text_raw.trim();
                const SHIFTS: &[&str] = &[
                    "多年以前",
                    "回想起",
                    "那一年",
                    "回到现实",
                    "回到現實",
                    "镜头转向",
                    "鏡頭轉向",
                    "话分两头",
                    "話分兩頭",
                    "Years earlier",
                    "Back in ",
                ];
                const ACTIONS: &[&str] = &[
                    "推门而入",
                    "推門而入",
                    "走进房间",
                    "走進房間",
                    "转身离开",
                    "轉身離開",
                    "走了出去",
                    "退了出去",
                    " entered the room",
                    " left the room",
                ];
                s.kind == SegmentKind::Narration
                    && (aw_text::is_scene_break(text)
                        || SHIFTS.iter().any(|t| text.starts_with(t))
                        || ACTIONS.iter().any(|t| text.contains(t)))
            })
            .map(|s| s.id)
            .collect())
    }
    pub fn save_scene(
        &self,
        start: i64,
        place: &str,
        moment: &str,
        people: &str,
        locked: bool,
    ) -> Result<(), ProjectError> {
        let tx = self.edit("设置场景")?;
        let s = self.segment(start)?;
        let uid = self.text_identity(start)?.uid;
        if tx.prepare("SELECT 1 FROM scene WHERE start_uid=?1 AND locked AND (place<>?2 OR moment<>?3 OR people<>?4)")?.exists(params![uid,place,moment,people])?{
            return Err(ProjectError::Invalid("请先解除场景锁定".into()))
        }
        tx.execute("INSERT INTO scene(chapter_id,start_uid,place,moment,people,locked) VALUES(?1,?2,?3,?4,?5,?6)
            ON CONFLICT(start_uid) DO UPDATE SET place=excluded.place,moment=excluded.moment,people=excluded.people,locked=excluded.locked",
            params![s.chapter_id,uid,place,moment,people,locked])?;
        note_chapter_change(&tx, s.chapter_id, ChapterChange::Text)?;
        tx.commit()
    }
    pub fn merge_scene(&self, id: i64) -> Result<(), ProjectError> {
        let tx = self.edit("合入上一场")?;
        let ch: i64 = tx.query_row("SELECT chapter_id FROM scene WHERE id=?1", [id], |r| {
            r.get(0)
        })?;
        if tx.execute("DELETE FROM scene WHERE id=?1 AND locked=0", [id])? == 0 {
            return Err(ProjectError::Invalid("请先解除场景锁定".into()));
        }
        note_chapter_change(&tx, ch, ChapterChange::Text)?;
        tx.commit()
    }
    pub fn anchors(&self, ch: i64) -> Result<Vec<Anchor>, ProjectError> {
        Ok(self
            .conn
            .prepare(
                "SELECT a.id,a.name,s.id,e.id,start_offset,end_offset,degraded FROM anchor a
         LEFT JOIN segment s ON s.text_uid=a.start_uid LEFT JOIN segment e ON e.text_uid=a.end_uid
         WHERE a.chapter_id=?1 ORDER BY a.id",
            )?
            .query_map([ch], |r| {
                Ok(Anchor {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    start: r.get(2)?,
                    end: r.get(3)?,
                    start_offset: r.get(4)?,
                    end_offset: r.get(5)?,
                    degraded: r.get(6)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }
    pub fn save_anchor(
        &self,
        id: Option<i64>,
        name: &str,
        first: i64,
        last: i64,
        from: Option<u32>,
        to: Option<u32>,
    ) -> Result<(), ProjectError> {
        let tx = self.edit("保存范围标记")?;
        let (ch, _, _) = self.selection(first, last)?;
        if let Some(id) = id
            && !tx
                .prepare("SELECT 1 FROM anchor WHERE id=?1")?
                .exists([id])?
        {
            return Err(ProjectError::Invalid("找不到这个标记，可能已被删除".into()));
        }
        if name.trim().is_empty()
            || from.is_some_and(|i| {
                self.segment(first)
                    .is_ok_and(|s| i as usize > s.text_raw.chars().count())
            })
            || to.is_some_and(|i| {
                self.segment(last)
                    .is_ok_and(|s| i as usize > s.text_raw.chars().count())
            })
            || first == last && matches!((from,to),(Some(x),Some(y)) if x>y)
        {
            return Err(ProjectError::Invalid("请填写标记名并检查句内位置".into()));
        }
        let (a, b) = (
            self.text_identity(first)?.uid,
            self.text_identity(last)?.uid,
        );
        let changed=tx.execute("INSERT INTO anchor(id,chapter_id,name,start_uid,end_uid,start_offset,end_offset,degraded)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET name=excluded.name,start_uid=excluded.start_uid,
            end_uid=excluded.end_uid,start_offset=excluded.start_offset,end_offset=excluded.end_offset,degraded=excluded.degraded
            WHERE chapter_id=excluded.chapter_id",params![id,ch,name.trim(),a,b,from,to,from.is_some()||to.is_some()])?;
        if changed != 1 {
            return Err(ProjectError::Invalid("标记不属于本章".into()));
        }
        tx.commit()
    }
    pub fn delete_anchor(&self, id: i64) -> Result<(), ProjectError> {
        let tx = self.edit("删除标记")?;
        tx.execute("DELETE FROM anchor WHERE id=?1", [id])?;
        tx.commit()
    }
    pub fn insert_paragraph(&self, before: i64, text: &str) -> Result<i64, ProjectError> {
        let tx = self.edit("插入段落")?;
        let old = self.segment(before)?;
        if old.kind == SegmentKind::Heading {
            return Err(ProjectError::Invalid("请选择正文段落".into()));
        }
        let idx: u32 = tx.query_row(
            "SELECT min(idx) FROM segment WHERE chapter_id=?1 AND para_idx=?2",
            params![old.chapter_id, old.para_idx],
            |r| r.get(0),
        )?;
        let narrator: i64 = tx.query_row(
            "SELECT id FROM character WHERE is_narrator AND book_id=?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        let added = crate::segments::paragraph(
            text.trim(),
            old.para_idx,
            old.lang,
            &self.lexicon_for(Some(narrator))?,
        );
        if added.is_empty() {
            return Err(ProjectError::Invalid("段落不能为空".into()));
        }
        let n = added.len() as u32;
        tx.execute(
            "UPDATE segment SET idx=idx+?1,para_idx=para_idx+1 WHERE chapter_id=?2 AND idx>=?3",
            params![n, old.chapter_id, idx],
        )?;
        crate::create::insert_segments(
            &tx,
            old.chapter_id,
            idx,
            Some(narrator),
            SegmentStatus::Pending,
            &added,
        )?;
        let uid: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        tx.execute("UPDATE segment SET para_uid=?1,rev=(SELECT max(coalesce(max(rev),0),(SELECT value FROM revision_floor))+1 FROM segment) WHERE chapter_id=?2 AND idx>=?3 AND idx<?4",params![uid,old.chapter_id,idx,idx+n])?;
        let first = self
            .segment_id_at(old.chapter_id, idx)?
            .ok_or(ProjectError::NotFound)?;
        self.finish_text_edit(&tx, old.chapter_id)?;
        tx.commit()?;
        Ok(first)
    }
    pub fn remove_sentence(&self, id: i64, join_previous: bool) -> Result<(), ProjectError> {
        let tx = self.edit(if join_previous {
            "合并句子"
        } else {
            "删除句子"
        })?;
        let s = self.segment(id)?;
        if s.kind == SegmentKind::Heading {
            return Err(ProjectError::Invalid("不能删除章标题".into()));
        }
        let uid = self.text_identity(id)?.uid;
        if tx
            .prepare("SELECT 1 FROM scene WHERE start_uid=?1 AND locked")?
            .exists([&uid])?
        {
            return Err(ProjectError::Invalid("请先解锁场景".into()));
        }
        if join_previous {
            let prev = s
                .idx
                .checked_sub(1)
                .and_then(|i| self.segment_id_at(s.chapter_id, i).ok().flatten())
                .ok_or_else(|| ProjectError::Invalid("没有前一句".into()))?;
            let p = self.segment(prev)?;
            let a = self.text_identity(prev)?;
            let b = self.text_identity(id)?;
            if p.kind != s.kind
                || s.kind == SegmentKind::Pause
                || p.character_id != s.character_id
                || p.voice_override != s.voice_override
                || p.emotion != s.emotion
                || p.intensity != s.intensity
                || a.performance != b.performance
                || tx
                    .prepare("SELECT 1 FROM scene WHERE start_uid=?1")?
                    .exists([&uid])?
            {
                return Err(ProjectError::Invalid(
                    "请先统一句型、角色、声音和表演，并确认中间没有场景边界".into(),
                ));
            }
            let join = |a: String, b: &str| {
                let need_space = a.ends_with(|c: char| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '!' | '?' | ',')
                }) && b.starts_with(|c: char| c.is_ascii_alphanumeric());
                a + if need_space { " " } else { "" } + b
            };
            let raw = join(p.text_raw, &s.text_raw);
            let manual = p.spoken_override || s.spoken_override;
            let spoken = if manual {
                join(p.text_spoken, &s.text_spoken)
            } else {
                crate::segments::spoken_for(
                    s.kind,
                    &raw,
                    p.lang,
                    &self.lexicon_for(p.character_id)?,
                )
            };
            tx.execute("UPDATE segment SET text_raw=?1,text_spoken=?2,spoken_override=?3,speaker_locked=speaker_locked OR ?4,
                emotion_locked=emotion_locked OR ?5,text_version=text_version+1,status='Stale',rev=rev+1 WHERE id=?6",
                params![raw,spoken,manual,s.speaker_locked,b.emotion_locked,prev])?;
            remap(&tx, &a.uid, &a.uid, &a.uid)?;
            remap(&tx, &uid, &a.uid, &a.uid)?;
        } else {
            crate::mix::reanchor_removed(&tx, s.chapter_id, s.idx, &uid)?;
        }
        tx.execute("DELETE FROM segment WHERE id=?1", [id])?;
        tx.execute(
            "UPDATE segment SET idx=idx-1 WHERE chapter_id=?1 AND idx>?2",
            params![s.chapter_id, s.idx],
        )?;
        self.finish_text_edit(&tx, s.chapter_id)?;
        tx.commit()
    }
    fn finish_text_edit(&self, tx: &Transaction<'_>, ch: i64) -> Result<(), ProjectError> {
        note_chapter_change(tx, ch, ChapterChange::Text)?;
        crate::write::refresh_chapter_stats(tx, ch)?;
        crate::characters::refresh_line_counts(tx, self.book_id)?;
        crate::write::touch(tx, self.book_id)
    }
}
