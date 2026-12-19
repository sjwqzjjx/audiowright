// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端花费上限（设计 §6）：提交云端句前检查“已花 + 在飞预留 + 本句”是否超过本书上限，
//! 超过就暂停整个渲染并通知一次；用户提高上限后 `resume` 重新读上限继续。

use aw_project::{CloudSpend, ProjectError};

use crate::events::RenderEvent;
use crate::routing::count_cloud_unready;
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

    /// 云端句合成成功：记账（钱已经花了，不论结果是否还用得上）。先记在内存，再写库；
    /// 写库失败时暂停渲染（存储故障走 M1 的存储暂停），金额留着下次补写，不会少记。
    pub fn charge(&mut self, cost: u64) {
        if cost == 0 {
            return;
        }
        self.spend.spent_micro = self.spend.spent_micro.saturating_add(cost);
        self.unbilled_micro = self.unbilled_micro.saturating_add(cost);
        self.flush_spend();
    }

    /// 把还没写进库的花费补写进去；失败时暂停并保留。
    pub fn flush_spend(&mut self) {
        if self.unbilled_micro == 0 {
            return;
        }
        match self.project.add_cloud_spent(self.unbilled_micro) {
            Ok(()) => self.unbilled_micro = 0,
            Err(e) => self.halt(&e),
        }
    }

    /// 从库里重读上限和已花（加上还没写进库的部分）。
    pub fn refresh_spend(&mut self) -> Result<(), ProjectError> {
        let s = self.project.cloud_spend()?;
        self.spend = CloudSpend {
            spent_micro: s.spent_micro.saturating_add(self.unbilled_micro),
            limit_micro: s.limit_micro,
        };
        Ok(())
    }

    /// 在飞请求结束或被中止：释放预留。
    pub fn release(&mut self, cost: u64) {
        self.reserved_micro = self.reserved_micro.saturating_sub(cost);
    }

    /// resume：清掉暂停标记，补写欠着的花费，重读上限（用户可能刚提高了上限）。
    pub fn reload_spend(&mut self) {
        self.spend_halted = false;
        self.cloud_block_halted = false;
        self.flush_spend();
        if let Err(e) = self.refresh_spend() {
            self.halt(&e);
        }
    }

    /// 有句子要用云端声音但云端用不了：暂停整个渲染，只通知一次，句子留在待合成。
    pub fn cloud_voice_blocked(&mut self) -> Result<(), ProjectError> {
        self.paused = true;
        if self.cloud_block_halted {
            return Ok(());
        }
        self.cloud_block_halted = true;
        let count = count_cloud_unready(
            &self.project,
            self.book_voice.as_deref(),
            &self.voice_default,
        )?;
        self.emit(RenderEvent::CloudVoiceBlocked {
            segments: count,
            message: self.engines.blocked_message(count),
        });
        Ok(())
    }
}
