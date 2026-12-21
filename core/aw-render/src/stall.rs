// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 卡住检测（设计 §11-1）：记最近完成句的引擎耗时；有在飞请求、超过阈值没有新完成的句子时
//! 发一次 `RenderStalled`。阈值 = max(倍数 × 中位数, 下限)，首句完成前用单独的较长阈值。

use std::time::{Duration, Instant};

/// 卡住判定的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallPolicy {
    /// 中位数的倍数。
    pub factor: u32,
    /// 阈值下限。
    pub floor: Duration,
    /// 还没有任何完成句时的阈值（首句要加载模型，较慢）。
    pub first: Duration,
}

impl Default for StallPolicy {
    fn default() -> Self {
        Self {
            factor: 6,
            floor: Duration::from_secs(120),
            first: Duration::from_secs(600),
        }
    }
}

/// 只看最近这么多句的耗时。
const RECENT: usize = 20;

/// 按最近耗时算阈值：没有记录时用 `first`，否则 max(factor × 中位数, floor)。
pub fn stall_threshold(recent: &[Duration], policy: &StallPolicy) -> Duration {
    if recent.is_empty() {
        return policy.first;
    }
    let mut sorted = recent.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    median.saturating_mul(policy.factor).max(policy.floor)
}

/// 渲染循环里的看门狗。
#[derive(Debug)]
pub(crate) struct StallWatch {
    policy: StallPolicy,
    recent: Vec<Duration>,
    /// 最近一次“有进展”：有句子完成，或在飞请求从无到有。
    since: Option<Instant>,
    notified: bool,
}

impl StallWatch {
    pub fn new(policy: StallPolicy) -> Self {
        Self {
            policy,
            recent: Vec::with_capacity(RECENT),
            since: None,
            notified: false,
        }
    }

    /// 提交前在飞请求为空：从现在开始计时。
    pub fn started(&mut self, now: Instant) {
        self.since = Some(now);
        self.notified = false;
    }

    /// 一句从引擎回来（成功或失败都算进展）。
    pub fn completed(&mut self, took: Duration, now: Instant) {
        if self.recent.len() == RECENT {
            self.recent.remove(0);
        }
        self.recent.push(took);
        self.since = Some(now);
        self.notified = false;
    }

    /// 下一次该检查的时刻；没有在飞请求、或这次已通知过时为 None。
    pub fn deadline(&self, busy: bool) -> Option<Instant> {
        if !busy || self.notified {
            return None;
        }
        let threshold = stall_threshold(&self.recent, &self.policy);
        self.since.map(|t| t + threshold)
    }

    /// 到点了：返回卡住了多久（毫秒），同一次卡住只返回一次。
    pub fn fire(&mut self, busy: bool, now: Instant) -> Option<u64> {
        let due = self.deadline(busy)?;
        if now < due {
            return None;
        }
        self.notified = true;
        let since = self.since?;
        Some(u64::try_from(now.duration_since(since).as_millis()).unwrap_or(u64::MAX))
    }
}
