// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端花费上限（设计 §6）：提交云端句前检查“已花 + 在飞预留 + 本句”是否超过本书上限，
//! 超过就暂停整个渲染并通知一次；用户提高上限后 `resume` 重新读上限继续。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::{EngineKind, RateLimitPolicy};
use aw_project::{CloudOutcome, ProjectError};

use crate::events::RenderEvent;
use crate::routing::count_cloud_unready;
use crate::scheduler::Scheduler;

/// 单个渲染会话的云端计量。耗时为各请求的累计值，并发时会重叠。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CloudMetrics {
    pub logical_calls: u64,
    pub retries: u64,
    pub attempt_ms: u64,
    pub retry_wait_ms: u64,
    pub reserved_micro: u64,
    pub unknown_requests: u64,
    pub unknown_micro: u64,
    pub concurrency: u32,
}

pub(crate) struct Retry {
    first: Instant,
    last: Instant,
    failures: u32,
}

/// 不同键的成功可以恢复通道，但不能重置出错请求自己的次数和期限。
#[derive(Default)]
pub(crate) struct CloudLedger {
    pub retries: HashMap<String, Retry>,
    pub blocked: HashMap<String, &'static str>,
    pub stats: CloudMetrics,
    deferred: Vec<(String, CloudOutcome)>,
    attempt_time: Duration,
    retry_wait: Duration,
}

impl CloudLedger {
    pub fn submit(&mut self, key: &str, now: Instant) {
        if let Some(retry) = self.retries.get(key) {
            self.stats.retries += 1;
            self.retry_wait += now.duration_since(retry.last);
        } else {
            self.stats.logical_calls += 1;
        }
    }

    pub fn complete(&mut self, key: &str, started: Instant, now: Instant, retry: bool) {
        self.attempt_time += now.duration_since(started);
        if retry {
            let state = self.retries.entry(key.to_owned()).or_insert(Retry {
                first: started,
                last: now,
                failures: 0,
            });
            state.failures = state.failures.saturating_add(1);
            state.last = now;
        } else {
            self.retries.remove(key);
        }
    }

    pub fn retry_expired(&self, key: &str, policy: RateLimitPolicy) -> bool {
        self.retries.get(key).is_some_and(|r| {
            r.failures > policy.max_backoffs || r.first.elapsed() >= policy.max_total_backoff
        })
    }
}

/// 微元 → “¥1.23”（分以下四舍五入）。
pub fn format_yuan(micro: u64) -> String {
    let fen = micro.saturating_add(5_000) / 10_000;
    format!("¥{}.{:02}", fen / 100, fen % 100)
}

impl Scheduler {
    pub fn cloud_metrics(&mut self) -> Result<CloudMetrics, ProjectError> {
        self.refresh_spend()?;
        Ok(CloudMetrics {
            reserved_micro: self.reserved_micro,
            concurrency: self.engines.limit(EngineKind::Volc) as u32,
            attempt_ms: self.cloud.attempt_time.as_millis() as u64,
            retry_wait_ms: self.cloud.retry_wait.as_millis() as u64,
            ..self.cloud.stats
        })
    }

    pub fn over_limit(&self, cost: u64) -> bool {
        self.spend.limit_micro.is_some_and(|limit| {
            self.spend
                .spent_micro
                // 未决费用不写为已扣款，但上限要留出这部分。
                .saturating_add(self.cloud.stats.unknown_micro)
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
        let pending = if self.cloud.stats.unknown_micro > 0 {
            format!(
                "，另有 {} 计费未决，请先核对服务账单",
                format_yuan(self.cloud.stats.unknown_micro)
            )
        } else {
            String::new()
        };
        self.emit(RenderEvent::CloudSpendLimitReached {
            spent_micro: spent,
            limit_micro: limit,
            message: format!(
                "本书的云端花费已到上限（已花 {}{pending}，上限 {}），渲染已暂停：提高上限后点“继续”",
                format_yuan(spent),
                format_yuan(limit)
            ),
        });
    }

    /// 写库失败时保留原请求编号。恢复后逐笔补写，进程退出则原预留仍可接管。
    pub fn settle(&mut self, id: String, outcome: CloudOutcome) {
        self.cloud.deferred.push((id, outcome));
        self.flush_spend();
    }

    fn flush_spend(&mut self) {
        while let Some((id, outcome)) = self.cloud.deferred.last() {
            if let Err(e) = self.project.finish_cloud_request(id, *outcome) {
                self.halt(&e);
                return;
            }
            self.cloud.deferred.pop();
        }
    }

    /// 核账可以来自另一个窗口，提交前和展示统计时都要读取同一事务中的最新值。
    pub fn refresh_spend(&mut self) -> Result<(), ProjectError> {
        let (spend, rows) = self.project.cloud_billing()?;
        self.spend = spend;
        self.cloud.blocked.clear();
        self.cloud.stats.unknown_requests = 0;
        self.cloud.stats.unknown_micro = 0;
        for row in rows {
            let message = if row.charged {
                "云端合成已计费但音频未能保存，请在云端设置中核账"
            } else {
                self.cloud.stats.unknown_requests += 1;
                self.cloud.stats.unknown_micro =
                    self.cloud.stats.unknown_micro.saturating_add(row.micro);
                "计费结果不明，请在云端设置中核对服务账单"
            };
            self.cloud.blocked.insert(row.render_key, message);
        }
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
