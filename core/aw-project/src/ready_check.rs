// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 撤销 / 重做恢复出的“已就绪”只是当时的结果：声音、档位、换一版可能在历史之外变过。
//! 这里记下待复核的句子，渲染器启动时（以及运行中下一次排队、聚焦、播放提示时）按当前配置重算缓存键，不一致的置过时。

use rusqlite::params;

use crate::characters::STALE_SET;
use crate::{Project, ProjectError, RenderCandidate};

impl Project {
    /// 有没有待复核的恢复音频（只读，渲染器每次操作前先用它判断，免得空跑写语句）。
    pub fn has_ready_checks(&self) -> Result<bool, ProjectError> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM ready_check LIMIT 1")?
            .exists([])?)
    }

    /// 待复核的恢复音频（已删除或已不是就绪的句子顺手清掉）。
    pub fn restored_ready_checks(&self) -> Result<Vec<RenderCandidate>, ProjectError> {
        self.conn.execute(
            "DELETE FROM ready_check WHERE segment_id NOT IN \
             (SELECT id FROM segment WHERE status = 'Ready' AND render_key IS NOT NULL)",
            [],
        )?;
        self.query_candidates(
            "WHERE s.id IN (SELECT segment_id FROM ready_check) ORDER BY s.id",
            [],
        )
    }

    /// 复核一句：`current_key` 是按当前配置算出的键（`None` 表示现在算不出，例如云端未配置），
    /// 与恢复的键不同就置过时（之后渲染时若键其实没变，会直接命中缓存，不重新合成、不计费）。
    /// 期间又被改过（rev 变了）的句子只清标记。返回是否置了过时。
    pub fn settle_ready_check(
        &self,
        id: i64,
        rev: i64,
        current_key: Option<&str>,
    ) -> Result<bool, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            &format!(
                "UPDATE segment SET {STALE_SET} WHERE id = ?1 AND rev = ?2 AND status = 'Ready' \
                 AND render_key IS NOT ?3"
            ),
            params![id, rev, current_key],
        )?;
        tx.execute("DELETE FROM ready_check WHERE segment_id = ?1", [id])?;
        tx.commit()?;
        Ok(n > 0)
    }
}
