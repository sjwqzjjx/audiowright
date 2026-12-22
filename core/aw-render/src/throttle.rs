// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端限流（评审 §5）：被限流时只退避 / 暂停云端通道，本机句子照常合成。
//!
//! - 一“轮”限流从第一次被限流开始，到下一次云端成功为止。
//! - 每波第一次被限流：云端并发减半（至少 1），按 `backoff_base * 2^次数` 退避，服务端给了
//!   Retry-After 就至少等那么久（不截断）；自己算的单次退避不超过 `backoff_max`。退避期间云端通道数按 0 算。
//! - 同波或迟到的请求也计入限流请求数，按 Retry-After 延长等待，不重复减并发或翻倍退避。
//! - 一轮内限流请求数、退避次数或累计等待超出预算，云端暂停，等用户“继续”。
//! - 云端连续成功 `RAMP_SUCCESSES` 次，并发加 1，直到配置值。

use std::time::{Duration, Instant};

/// 连续成功这么多次，云端并发加 1。
const RAMP_SUCCESSES: u32 = 4;

/// 云端限流的预算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitPolicy {
    /// 一轮里第一次退避的时长，之后每次翻倍。
    pub backoff_base: Duration,
    /// 自己算的单次退避上限。服务端 Retry-After 建议更久时照它（仍受 `max_total_backoff` 约束）。
    pub backoff_max: Duration,
    /// 一轮里限流、服务忙等可重试拒绝的总预算。
    pub max_limited_requests: u32,
    /// 一轮最多退避几波。默认重试三次，单路含首次共四次请求。
    pub max_backoffs: u32,
    /// 累计退避上限，同时限制同键从首次提交到再次提交的时间。
    pub max_total_backoff: Duration,
}

impl Default for RateLimitPolicy {
    fn default() -> Self {
        Self {
            backoff_base: Duration::from_secs(2),
            backoff_max: Duration::from_secs(60),
            max_limited_requests: 8,
            max_backoffs: 3,
            max_total_backoff: Duration::from_secs(180),
        }
    }
}

/// 一次被限流之后怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// 从现在起还要等这么久（新一波退避或服务端延长等待）。
    Backoff(Duration),
    /// 同一波请求，无需延长等待。
    Absorbed,
    /// 超出预算：云端暂停，等“继续”。刚转入暂停时为 true（只通知一次）。
    Halt { first: bool },
}

pub(crate) struct CloudThrottle {
    policy: RateLimitPolicy,
    configured: usize,
    limit: usize,
    /// 本轮已经退避的次数（决定下一次退避时长）。
    level: u32,
    until: Option<Instant>,
    /// 即使用户提前点了继续，也不能缩短服务端要求的最低等待。
    server_until: Option<Instant>,
    /// 最近一次退避（或继续）开始的时刻：早于它发出的请求不触发新一波退避。
    cut_at: Option<Instant>,
    rejected: u32,
    limited: u32,
    waited: Duration,
    successes: u32,
    halted: bool,
}

impl CloudThrottle {
    pub fn new(policy: RateLimitPolicy, configured: usize) -> Self {
        let configured = configured.max(1);
        Self {
            policy,
            configured,
            limit: configured,
            level: 0,
            until: None,
            server_until: None,
            cut_at: None,
            rejected: 0,
            limited: 0,
            waited: Duration::ZERO,
            successes: 0,
            halted: false,
        }
    }

    /// 当前云端可用的通道数：暂停或退避中为 0。
    pub fn limit(&self, now: Instant) -> usize {
        if self.halted || self.backing_off(now) {
            0
        } else {
            self.limit
        }
    }

    pub fn backing_off(&self, now: Instant) -> bool {
        self.until.is_some_and(|t| now < t)
    }

    pub fn halted(&self) -> bool {
        self.halted
    }

    /// 到期后仍保留唤醒，直到调度循环在取句前消费。避免取句期间到期漏掉重扫。
    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }

    pub fn take_expired(&mut self, now: Instant) -> bool {
        self.until.take_if(|end| *end <= now).is_some()
    }

    pub fn on_success(&mut self) {
        self.level = 0;
        self.rejected = 0;
        self.limited = 0;
        self.waited = Duration::ZERO;
        self.successes += 1;
        if self.successes >= RAMP_SUCCESSES && self.limit < self.configured {
            self.limit += 1;
            self.successes = 0;
        }
    }

    /// `sent_at` 是这个请求发出的时刻。
    pub fn on_rate_limited(
        &mut self,
        now: Instant,
        sent_at: Instant,
        retry_after: Option<Duration>,
    ) -> Verdict {
        self.limited = self.limited.saturating_add(1);
        self.on_rejected(now, sent_at, retry_after)
    }

    /// 服务忙、建连失败和限流共用总预算，只有真正的限流计入界面的限流次数。
    pub fn on_rejected(
        &mut self,
        now: Instant,
        sent_at: Instant,
        retry_after: Option<Duration>,
    ) -> Verdict {
        if let Some(end) = retry_after.and_then(|wait| now.checked_add(wait)) {
            self.server_until = self.server_until.max(Some(end));
        }
        self.successes = 0;
        self.rejected = self.rejected.saturating_add(1);
        if self.halted {
            return Verdict::Halt { first: false };
        }
        if self.rejected > self.policy.max_limited_requests {
            return self.halt();
        }
        let same_wave = self.backing_off(now) || self.cut_at.is_some_and(|cut| sent_at < cut);
        let mut wait = retry_after.unwrap_or_default();
        let remaining = self
            .until
            .map_or(Duration::ZERO, |end| end.saturating_duration_since(now));
        if same_wave {
            if wait <= remaining {
                return Verdict::Absorbed;
            }
        } else {
            if self.level >= self.policy.max_backoffs {
                return self.halt();
            }
            let exp = self
                .policy
                .backoff_base
                .saturating_mul(2u32.saturating_pow(self.level.min(16)));
            wait = wait.max(exp.min(self.policy.backoff_max));
        }
        // 重叠时段只计一次。超长的 Retry-After 不能截短后提前发请求。
        let extra = wait - remaining;
        if extra > self.policy.max_total_backoff - self.waited {
            return self.halt();
        }
        let Some(end) = now.checked_add(wait) else {
            return self.halt();
        };
        self.waited += extra;
        self.until = Some(end);
        if !same_wave {
            self.level += 1;
            self.cut_at = Some(now);
            self.limit = (self.limit / 2).max(1);
        }
        Verdict::Backoff(wait)
    }

    /// 云端不可用（凭据、网络等）：直接暂停云端。返回是否刚转入暂停。
    pub fn halt_unavailable(&mut self) -> bool {
        matches!(self.halt(), Verdict::Halt { first: true })
    }

    /// 外部要求只暂停云端（例如界面内部重启渲染器时保留“云端已暂停”）：不派发云端句，
    /// 等 `resume`。已在暂停中时什么也不改。
    pub fn pause(&mut self) {
        self.halt();
    }

    fn halt(&mut self) -> Verdict {
        let first = !self.halted;
        self.halted = true;
        self.until = None;
        Verdict::Halt { first }
    }

    /// 用户点“继续”：清掉暂停和本轮计数；并发保持降低后的值，靠成功慢慢升回去。
    /// 暂停前已发出、继续后才返回的限流请求仍遵守服务端等待时间。
    pub fn resume(&mut self, now: Instant) {
        self.halted = false;
        self.until = self.server_until.filter(|end| *end > now);
        self.cut_at = Some(now);
        self.level = 0;
        self.rejected = 0;
        self.limited = 0;
        self.waited = Duration::ZERO;
        self.successes = 0;
    }

    pub fn policy(&self) -> RateLimitPolicy {
        self.policy
    }

    pub fn limited_count(&self) -> u32 {
        self.limited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> RateLimitPolicy {
        RateLimitPolicy {
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(10),
            max_limited_requests: 5,
            max_backoffs: 5,
            max_total_backoff: Duration::from_secs(20),
        }
    }

    #[test]
    fn expired_deadline_wakes_scheduler_exactly_once() {
        let mut th = CloudThrottle::new(policy(), 4);
        let t = Instant::now();
        th.on_rate_limited(t, t, None);
        th.on_rate_limited(t, t, Some(Duration::from_secs(3)));
        assert!(!th.take_expired(t + Duration::from_secs(1)));
        // 模拟取句跨过截止时刻，注册定时器时仍能拿到已到期的唤醒。
        let after = t + Duration::from_secs(4);
        assert_eq!(th.limit(after), 2);
        assert_eq!(th.deadline(), Some(t + Duration::from_secs(3)));
        assert!(th.take_expired(after));
        assert_eq!(th.deadline(), None);
        assert!(!th.take_expired(after));
    }

    #[test]
    fn default_single_lane_stops_on_fourth_attempt() {
        let mut th = CloudThrottle::new(RateLimitPolicy::default(), 1);
        let mut now = Instant::now();
        for seconds in [2, 4, 8] {
            let wait = Duration::from_secs(seconds);
            assert_eq!(th.on_rate_limited(now, now, None), Verdict::Backoff(wait));
            now += wait;
        }
        assert_eq!(
            th.on_rate_limited(now, now, None),
            Verdict::Halt { first: true }
        );
        assert_eq!(th.limited_count(), 4);
    }

    #[test]
    fn same_wave_extends_only_to_latest_deadline() {
        let mut th = CloudThrottle::new(RateLimitPolicy::default(), 4);
        let sent = Instant::now();
        let t = sent + Duration::from_millis(10);
        th.on_rate_limited(t, sent, None);
        let later = t + Duration::from_millis(1);
        th.on_rate_limited(later, sent, Some(Duration::from_secs(60)));
        th.on_rate_limited(later, sent, Some(Duration::from_secs(30)));
        th.on_rate_limited(later, sent, None);
        let end = later + Duration::from_secs(60);
        assert_eq!(th.limit(t + Duration::from_secs(60)), 0);
        assert_eq!(th.limit(end), 2, "同波四次限流只减一次并发");
        assert_eq!(
            th.on_rate_limited(end, end, None),
            Verdict::Backoff(Duration::from_secs(4))
        );
    }

    #[test]
    fn only_extension_counts_towards_total_budget() {
        let mut th = CloudThrottle::new(policy(), 4);
        let sent = Instant::now();
        let t = sent + Duration::from_secs(1);
        th.on_rate_limited(t, sent, Some(Duration::from_secs(10)));
        let later = t + Duration::from_secs(5);
        th.on_rate_limited(later, sent, Some(Duration::from_secs(15)));
        assert_eq!(th.limit(t + Duration::from_secs(20)), 2, "重叠部分只计一次");
        assert_eq!(
            th.on_rate_limited(later, sent, Some(Duration::from_secs(16))),
            Verdict::Halt { first: true }
        );
        assert_eq!(
            th.on_rate_limited(later, sent, None),
            Verdict::Halt { first: false }
        );
    }

    #[test]
    fn late_retry_after_reopens_wait_without_halving_again() {
        let mut th = CloudThrottle::new(policy(), 4);
        let sent = Instant::now();
        th.on_rate_limited(sent + Duration::from_millis(1), sent, None);
        let late = sent + Duration::from_secs(3);
        th.on_rate_limited(late, sent, Some(Duration::from_secs(5)));
        assert_eq!(th.limit(late), 0);
        assert_eq!(th.limit(late + Duration::from_secs(5)), 2);
    }

    #[test]
    fn first_limit_halves_and_backs_off_same_wave_absorbed() {
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        assert_eq!(th.limit(t0), 4);
        assert_eq!(
            th.on_rate_limited(t0, t0, None),
            Verdict::Backoff(Duration::from_secs(1))
        );
        assert_eq!(th.limit(t0), 0, "退避中没有云端通道");
        assert_eq!(th.on_rate_limited(t0, t0, None), Verdict::Absorbed);
        assert_eq!(th.on_rate_limited(t0, t0, None), Verdict::Absorbed);
        let after = t0 + Duration::from_secs(1);
        assert_eq!(th.limit(after), 2, "并发减半");
        assert_eq!(th.deadline(), Some(after));
    }

    #[test]
    fn backoff_doubles_and_respects_retry_after_and_cap() {
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        assert_eq!(
            th.on_rate_limited(t0, t0, None),
            Verdict::Backoff(Duration::from_secs(1))
        );
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            th.on_rate_limited(t1, t1, Some(Duration::from_secs(5))),
            Verdict::Backoff(Duration::from_secs(5)),
            "服务端建议的等待更长时照它"
        );
        let t2 = t1 + Duration::from_secs(5);
        assert_eq!(
            th.on_rate_limited(t2, t2, None),
            Verdict::Backoff(Duration::from_secs(4)),
            "自己算的退避继续翻倍"
        );
        let t3 = t2 + Duration::from_secs(4);
        assert_eq!(
            th.on_rate_limited(t3, t3, None),
            Verdict::Backoff(Duration::from_secs(8))
        );
        let t4 = t3 + Duration::from_secs(8);
        assert_eq!(
            th.on_rate_limited(t4, t4, None),
            Verdict::Halt { first: true },
            "下一次 16 秒截到 10 秒，累计 1 + 5 + 4 + 8 + 10 超过 20 秒的总预算"
        );
        assert_eq!(th.limit(t4), 0);
    }

    #[test]
    fn long_retry_after_is_honored_not_truncated() {
        let mut p = policy();
        p.max_total_backoff = Duration::from_secs(120);
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(p, 4);
        assert_eq!(
            th.on_rate_limited(t0, t0, Some(Duration::from_secs(60))),
            Verdict::Backoff(Duration::from_secs(60)),
            "高于 backoff_max 也照服务端的等"
        );
        assert_eq!(th.limit(t0 + Duration::from_secs(59)), 0);
        let t1 = t0 + Duration::from_secs(60);
        assert_eq!(
            th.on_rate_limited(t1, t1, Some(Duration::from_secs(90))),
            Verdict::Halt { first: true },
            "超出总预算就暂停，而不是截短后提前重发"
        );
    }

    #[test]
    fn request_budget_halts_once() {
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        for _ in 0..5 {
            assert_ne!(
                th.on_rate_limited(t0, t0, None),
                Verdict::Halt { first: true }
            );
        }
        assert_eq!(
            th.on_rate_limited(t0, t0, None),
            Verdict::Halt { first: true }
        );
        assert_eq!(
            th.on_rate_limited(t0, t0, None),
            Verdict::Halt { first: false }
        );
        assert!(th.halted());
        assert_eq!(th.limit(t0 + Duration::from_secs(3600)), 0);
        assert_eq!(th.deadline(), None);
        th.resume(t0);
        assert!(!th.halted());
        assert!(th.limit(t0) >= 1);
    }

    #[test]
    fn total_backoff_budget_halts() {
        let mut p = policy();
        p.max_limited_requests = 100;
        p.max_total_backoff = Duration::from_secs(4);
        let mut th = CloudThrottle::new(p, 4);
        let mut now = Instant::now();
        // 1 + 2 = 3 秒，下一次 4 秒会超出 4 秒的总预算
        for want in [1, 2] {
            assert_eq!(
                th.on_rate_limited(now, now, None),
                Verdict::Backoff(Duration::from_secs(want))
            );
            now += Duration::from_secs(want);
        }
        assert_eq!(
            th.on_rate_limited(now, now, None),
            Verdict::Halt { first: true }
        );
    }

    #[test]
    fn success_resets_round_and_ramps_up() {
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        th.on_rate_limited(t0, t0, None);
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(th.limit(t1), 2);
        for _ in 0..RAMP_SUCCESSES {
            th.on_success();
        }
        assert_eq!(th.limit(t1), 3);
        assert_eq!(th.limited_count(), 0);
        assert_eq!(
            th.on_rate_limited(t1, t1, None),
            Verdict::Backoff(Duration::from_secs(1)),
            "成功后重新从基础退避开始"
        );
    }

    /// 退避开始前就发出的慢请求，退避结束后才返回 429：只计数，不再翻倍退避、不再砍并发。
    #[test]
    fn late_429_from_before_cut_is_absorbed() {
        let t0 = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        let early = t0;
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            th.on_rate_limited(t1, early, None),
            Verdict::Backoff(Duration::from_secs(1))
        );
        let after = t1 + Duration::from_secs(2);
        assert_eq!(th.on_rate_limited(after, early, None), Verdict::Absorbed);
        assert_eq!(th.limit(after), 2, "迟到的 429 不再减半");
        // 退避之后新发的请求被限流才开始新一轮（翻倍）
        let fresh = t1 + Duration::from_millis(1500);
        assert_eq!(
            th.on_rate_limited(after, fresh, None),
            Verdict::Backoff(Duration::from_secs(2))
        );
    }

    #[test]
    fn manual_resume_does_not_shorten_server_delay() {
        let t = Instant::now();
        let mut th = CloudThrottle::new(policy(), 4);
        assert_eq!(
            th.on_rate_limited(t, t, Some(Duration::from_secs(30))),
            Verdict::Halt { first: true }
        );
        th.resume(t + Duration::from_secs(1));
        assert_eq!(th.limit(t + Duration::from_secs(29)), 0);
        assert!(th.limit(t + Duration::from_secs(30)) > 0);
    }

    #[test]
    fn unavailable_halts() {
        let mut th = CloudThrottle::new(policy(), 4);
        assert!(th.halt_unavailable());
        assert!(!th.halt_unavailable());
        assert_eq!(th.limit(Instant::now()), 0);
    }
}
