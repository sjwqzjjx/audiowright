// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 多声音与云端（设计 §4、§6）：单句换声音、按书累计的云端花费与上限、费用估算用的逐句数据。
//! 金额单位是“微元”（百万分之一元），整数累加没有浮点误差。

use rusqlite::params;

use crate::characters::{STALE_SET, count};
use crate::{Project, ProjectError, SegmentKind};

/// 一本书的云端花费。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudSpend {
    pub spent_micro: u64,
    /// None 表示不设上限。
    pub limit_micro: Option<u64>,
}

/// 估算费用用的一句：朗读章里未就绪的非停顿句。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceRow {
    pub kind: SegmentKind,
    pub text_spoken: String,
    pub voice_override: Option<String>,
    pub character_voice: Option<String>,
    pub is_narrator: bool,
}

fn to_sql(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn from_sql(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

impl Project {
    /// 单句换声音（None 或空串清除）。声音真的变了才置过时，返回 1 / 0。停顿句不能设声音。
    pub fn set_segment_voice_override(
        &self,
        id: i64,
        voice: Option<&str>,
    ) -> Result<u32, ProjectError> {
        let voice = voice.map(str::trim).filter(|v| !v.is_empty());
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT s.kind, s.voice_override FROM segment s JOIN chapter c ON c.id = s.chapter_id \
                 WHERE s.id = ?1 AND c.book_id = ?2",
                params![id, self.book_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        let Some((kind, old)) = row else {
            return Err(ProjectError::Invalid("找不到对应的句子".into()));
        };
        if SegmentKind::parse(&kind)? == SegmentKind::Pause {
            return Err(ProjectError::Invalid("停顿不能设置声音".into()));
        }
        if old.as_deref() == voice {
            return Ok(0);
        }
        let tx = self.edit("更换单句声音")?;
        let n = tx.execute(
            &format!("UPDATE segment SET voice_override = ?1, {STALE_SET} WHERE id = ?2"),
            params![voice, id],
        )?;
        tx.commit()?;
        Ok(count(n))
    }

    pub fn cloud_spend(&self) -> Result<CloudSpend, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT cloud_spent_micro, cloud_limit_micro FROM book WHERE id = ?1",
            [self.book_id],
            |r| {
                Ok(CloudSpend {
                    spent_micro: from_sql(r.get(0)?),
                    limit_micro: r.get::<_, Option<i64>>(1)?.map(from_sql),
                })
            },
        )?)
    }

    /// 设置本书的云端花费上限（None 不设）。
    pub fn set_cloud_spend_limit(&self, limit_micro: Option<u64>) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE book SET cloud_limit_micro = ?1 WHERE id = ?2",
            params![limit_micro.map(to_sql), self.book_id],
        )?;
        Ok(())
    }

    /// 累加一次云端合成的花费。
    pub fn add_cloud_spent(&self, micro: u64) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE book SET cloud_spent_micro = MIN(cloud_spent_micro + ?1, ?2) WHERE id = ?3",
            params![to_sql(micro), i64::MAX, self.book_id],
        )?;
        Ok(())
    }

    /// 花费清零（用户在设置里“重新计算”）。
    pub fn reset_cloud_spent(&self) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE book SET cloud_spent_micro = 0 WHERE id = ?1",
            [self.book_id],
        )?;
        Ok(())
    }

    /// 朗读章里还没就绪的非停顿句，逐句回调（不整本读进内存）。
    pub fn for_each_unready_voice_row(
        &self,
        f: &mut dyn FnMut(VoiceRow),
    ) -> Result<(), ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.kind, s.text_spoken, s.voice_override, k.voice_id, COALESCE(k.is_narrator, 1) \
             FROM segment s JOIN chapter c ON c.id = s.chapter_id \
             LEFT JOIN character k ON k.id = s.character_id \
             WHERE c.book_id = ?1 AND c.narrate = 1 AND s.status != 'Ready' AND s.kind != 'Pause' \
             ORDER BY c.idx, s.idx",
        )?;
        let mut rows = stmt.query([self.book_id])?;
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            f(VoiceRow {
                kind: SegmentKind::parse(&kind)?,
                text_spoken: r.get(1)?,
                voice_override: r.get(2)?,
                character_voice: r.get(3)?,
                is_narrator: r.get(4)?,
            });
        }
        Ok(())
    }
}
