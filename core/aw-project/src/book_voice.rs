// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 书的默认声音（旁白和没指定声音的句子用它）。

use rusqlite::params;

use crate::{Project, ProjectError, SegmentKind, SegmentStatus};

impl Project {
    /// 书的默认声音；没设置时为空，由渲染器配置兜底。
    pub fn default_voice_id(&self) -> Result<Option<String>, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT default_voice_id FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?)
    }

    /// 设置默认声音。声音真的变了才把已就绪的非停顿句标为过时（rev + 1），返回标了几句；
    /// 没变返回 0、不动句子。渲染器启动时读一次默认声音，改完后需要重启渲染器。
    pub fn set_default_voice_id(&self, voice: Option<&str>) -> Result<u32, ProjectError> {
        let voice = voice.map(str::trim).filter(|v| !v.is_empty());
        if self.default_voice_id()?.as_deref() == voice {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE book SET default_voice_id = ?1 WHERE id = ?2",
            params![voice, self.book_id],
        )?;
        let n = tx.execute(
            "UPDATE segment SET status = ?1, rev = rev + 1 \
             WHERE status = ?2 AND kind != ?3 \
             AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?4)",
            params![
                SegmentStatus::Stale.as_str(),
                SegmentStatus::Ready.as_str(),
                SegmentKind::Pause.as_str(),
                self.book_id
            ],
        )?;
        tx.commit()?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }
}
