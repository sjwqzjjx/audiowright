// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端花费上限（设计 §6）：提交云端句前检查“已花 + 在飞预留 + 本句”是否超过本书上限，
//! 超过就暂停整个渲染并通知一次；用户提高上限后 `resume` 重新读上限继续。

use crate::events::RenderEvent;
use crate::scheduler::Scheduler;

/// 微元 → “¥1.23”（分以下四舍五入）。
pub fn format_yuan(micro: u64) -> String {
    let fen = micro.saturating_add(5_000) / 10_000;
    format!("¥{}.{:02}", fen / 100, fen % 100)
}

impl Scheduler {
    pub fn over_limit(&self, cost: u64) -> bool {
        self.spend.limit_micro.is_some_and(|limit| {
            self.spend
                .spent_micro
                .saturating_add(self.reserved_micro)
                .saturating_add(cost)
                > limit
        })
    }

    pub fn spend_limit_hit(&mut self) {
        self.paused = true;
        if self.spend_halted {
            return;
        }
        self.spend_halted = true;
        let limit = self.spend.limit_micro.unwrap_or(0);
        let spent = self.spend.spent_micro;
        self.emit(RenderEvent::CloudSpendLimitReached {
            spent_micro: spent,
            limit_micro: limit,
            message: format!(
                "本书的云端花费已到上限（已花 {}，上限 {}），渲染已暂停：提高上限后点“继续”",
                format_yuan(spent),
                format_yuan(limit)
            ),
        });
    }

    /// 云端句合成成功：记账（钱已经花了，不论结果是否还用得上）。
    pub fn charge(&mut self, cost: u64) -> Result<(), aw_project::ProjectError> {
        if cost == 0 {
            return Ok(());
        }
        self.project.add_cloud_spent(cost)?;
        self.spend.spent_micro = self.spend.spent_micro.saturating_add(cost);
        Ok(())
    }

    /// 在飞请求结束或被中止：释放预留。
    pub fn release(&mut self, cost: u64) {
        self.reserved_micro = self.reserved_micro.saturating_sub(cost);
    }

    /// resume：清掉花费暂停标记并重读上限（用户可能刚提高了上限）。
    pub fn reload_spend(&mut self) {
        self.spend_halted = false;
        if let Ok(s) = self.project.cloud_spend() {
            self.spend = s;
        }
    }
}
