// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 书的朗读模式（设计 §10.3）与云端选角的首次发送确认（§11-6）。

use rusqlite::params;

use crate::characters::STALE_SET;
use crate::{Project, ProjectError};

/// 单人朗读（全书一个声音、不带情绪）/ 多人演播（按角色分配声音）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NarrationMode {
    Single,
    Multi,
}

impl NarrationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Multi => "multi",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ProjectError> {
        match s {
            "single" => Ok(Self::Single),
            "multi" => Ok(Self::Multi),
            other => Err(ProjectError::Corrupt(format!("未知的朗读模式：{other}"))),
        }
    }
}

impl Project {
    pub fn narration_mode(&self) -> Result<NarrationMode, ProjectError> {
        let s: String = self.conn.query_row(
            "SELECT narration_mode FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        NarrationMode::parse(&s)
    }

    /// 切换朗读模式。真的变了时，已就绪的台词句置过时（声音和情绪会变；没变的会直接命中缓存），
    /// 返回置过时的句数；没变返回 0。渲染器启动时读一次模式，改完要重启渲染器。
    pub fn set_narration_mode(&self, mode: NarrationMode) -> Result<u32, ProjectError> {
        if self.narration_mode()? == mode {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE book SET narration_mode = ?1 WHERE id = ?2",
            params![mode.as_str(), self.book_id],
        )?;
        let n = tx.execute(
            &format!(
                "UPDATE segment SET {STALE_SET} WHERE status = 'Ready' AND kind = 'Dialogue' \
                 AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?1)"
            ),
            [self.book_id],
        )?;
        tx.commit()?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 用户已确认可以把本书台词发给哪个主机做选角（只存主机名）；没确认过为 None。
    pub fn casting_consent_host(&self) -> Result<Option<String>, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT casting_consent_host FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?)
    }

    /// 记下确认过的主机名（None 或空白清除）。
    pub fn set_casting_consent_host(&self, host: Option<&str>) -> Result<(), ProjectError> {
        let host = host.map(str::trim).filter(|h| !h.is_empty());
        self.conn.execute(
            "UPDATE book SET casting_consent_host = ?1 WHERE id = ?2",
            params![host, self.book_id],
        )?;
        Ok(())
    }
}
