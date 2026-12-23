// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 一次覆盖多句朗读稿，只占一步撤销。

use rusqlite::params;

use crate::{Project, ProjectError};

impl Project {
    /// 语义同 `set_spoken_text`，但文字没变的句子不动。`revision` 是调用方读取句子时的修订号，
    /// 之后项目改过就整批拒绝。返回改动的句数。允许清空：空白句不送合成，直接算就绪。
    pub fn set_spoken_texts(
        &self,
        revision: i64,
        edits: &[(i64, String)],
    ) -> Result<u32, ProjectError> {
        let tx = self.edit("批量修改朗读稿")?;
        if self.edit_revision()? != revision {
            return Err(ProjectError::Invalid(
                "项目已经改过，请重新检查后再试".into(),
            ));
        }
        let mut changed = 0;
        for (id, text) in edits {
            let n = tx.execute(
                "UPDATE segment SET text_spoken=?2,spoken_override=1,status='Stale',rev=rev+1
                 WHERE id=?1 AND text_spoken<>?2",
                params![id, text],
            )?;
            if n == 0 {
                // 没改到：要么文字相同，要么句子已经不在
                self.segment(*id)?;
            } else {
                changed += 1;
            }
        }
        tx.commit_undoable()?;
        Ok(changed)
    }
}
