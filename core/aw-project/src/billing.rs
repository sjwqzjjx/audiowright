// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 在发出可计费请求前落库。只有持有项目渲染锁的调度器可以预留、结束或接管请求。
//! 用户只能核对已结束或已接管的记录，清零和编辑历史都不改变同键保护。

use crate::{CloudSpend, Project, ProjectError};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

#[derive(Clone, Copy, Debug)]
pub enum CloudOutcome {
    Rejected,
    Unknown,
    Saved,
    CacheFailed,
    /// 用户主动取消（取消句子 / 章节 / 全部、停止渲染、关闭项目）时请求已经发出：直接放弃，
    /// 不留待核账记录、不拦截同一句；费用按已发出保守计入花费，免得超出用户设的上限。
    Abandoned,
}

pub struct PendingCloudCharge {
    pub id: String,
    pub render_key: String,
    pub chars: u64,
    pub micro: u64,
    pub created_at: i64,
    /// 音频保存失败但已经入账，核对时只解锁。
    pub charged: bool,
}

impl Project {
    /// 仅在刚取得独占渲染锁时调用。普通项目连接不能接管其他窗口的请求。
    pub fn recover_cloud_requests(&self) -> Result<(), ProjectError> {
        self.conn.execute(
            "UPDATE cloud_charge SET state='unknown' WHERE book_id=?1 AND state='active'",
            [self.book_id],
        )?;
        Ok(())
    }

    /// 每一次尝试使用独立编号，旧的核账操作不能解锁同键的新请求。
    pub fn reserve_cloud_request(
        &self,
        key: &str,
        chars: u64,
        micro: u64,
    ) -> Result<String, ProjectError> {
        let (Ok(chars), Ok(micro)) = (i64::try_from(chars), i64::try_from(micro)) else {
            return Err(ProjectError::Invalid("云端请求的字数或金额超出范围".into()));
        };
        Ok(self.conn.query_row(
            "INSERT INTO cloud_charge(book_id,render_key,chars,micro) VALUES(?1,?2,?3,?4) RETURNING id",
            params![self.book_id, key, chars, micro], |r| r.get(0),
        )?)
    }

    pub fn finish_cloud_request(
        &self,
        id: &str,
        outcome: CloudOutcome,
    ) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let sql = match outcome {
            CloudOutcome::Unknown => "UPDATE cloud_charge SET state='unknown'",
            CloudOutcome::CacheFailed => "UPDATE cloud_charge SET state='charged'",
            CloudOutcome::Rejected | CloudOutcome::Saved | CloudOutcome::Abandoned => {
                "DELETE FROM cloud_charge"
            }
        };
        let micro: i64 = tx.query_row(
            &format!("{sql} WHERE book_id=?1 AND id=?2 AND state='active' RETURNING micro"),
            params![self.book_id, id],
            |r| r.get(0),
        )?;
        if micro > 0
            && matches!(
                outcome,
                CloudOutcome::Saved | CloudOutcome::CacheFailed | CloudOutcome::Abandoned
            )
        {
            self.add_cloud_spent(micro as u64)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn pending_cloud_charges(&self) -> Result<Vec<PendingCloudCharge>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT id,render_key,chars,micro,created_at,state='charged' FROM cloud_charge
             WHERE book_id=?1 AND state!='active' ORDER BY created_at,id",
        )?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok(PendingCloudCharge {
                id: r.get(0)?,
                render_key: r.get(1)?,
                chars: r.get::<_, i64>(2)? as u64,
                micro: r.get::<_, i64>(3)? as u64,
                created_at: r.get(4)?,
                charged: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 同一快照读取，避免另一窗口核账时漏算或重复计算未决金额。
    pub fn cloud_billing(&self) -> Result<(CloudSpend, Vec<PendingCloudCharge>), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let snapshot = (self.cloud_spend()?, self.pending_cloud_charges()?);
        tx.commit()?;
        Ok(snapshot)
    }

    /// 按原请求的估算单价入账或确认未扣款。不存在、仍在飞、已核对的记录一律拒绝。
    pub fn resolve_cloud_charge(&self, id: &str, charged: bool) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row(
                "SELECT state FROM cloud_charge WHERE book_id=?1 AND id=?2",
                params![self.book_id, id],
                |r| r.get(0),
            )
            .optional()?;
        match state.as_deref() {
            None => {
                return Err(ProjectError::Invalid(
                    "找不到这条核账记录，可能已经核对过".into(),
                ));
            }
            Some("active") => {
                return Err(ProjectError::Invalid(
                    "这次云端请求还在进行中，结束后再核对".into(),
                ));
            }
            Some("charged") if !charged => {
                return Err(ProjectError::Invalid(
                    "这笔费用已经计入花费（服务已扣费、只是音频没保存成功），不能标为未扣款；请选“已扣费”解除拦截"
                        .into(),
                ));
            }
            _ => {}
        }
        let (micro, recorded): (i64, bool) = tx.query_row(
            "DELETE FROM cloud_charge WHERE book_id=?1 AND id=?2
             AND (state='unknown' OR (state='charged' AND ?3)) RETURNING micro,state='charged'",
            params![self.book_id, id, charged],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if charged && !recorded && micro > 0 {
            self.add_cloud_spent(micro as u64)?;
        }
        tx.commit()?;
        Ok(())
    }
}
