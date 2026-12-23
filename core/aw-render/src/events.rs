// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染器推送的事件（设计 §3.4）。

/// 云端暂停的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudPauseReason {
    /// 凭据错、服务不可用、连不上等。
    Unavailable,
    /// 持续限流，超出限流预算（被限流的请求数或累计退避时长）。
    RateLimited,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderEvent {
    SegmentStarted {
        segment_id: i64,
        chapter_id: i64,
    },
    /// `cached`：没有调用引擎（缓存命中，或停顿句 / 空白句）。
    SegmentReady {
        segment_id: i64,
        chapter_id: i64,
        duration_ms: u32,
        cached: bool,
    },
    SegmentFailed {
        segment_id: i64,
        chapter_id: i64,
        message: String,
        will_retry: bool,
    },
    ChapterReady {
        chapter_id: i64,
    },
    /// 至多每 250 ms 一次。
    Progress {
        queued_segments: u32,
        ready_segments: u32,
        failed_segments: u32,
    },
    /// 本机引擎不可用（或项目读写失败）：循环已暂停，等 `resume()`。
    EngineUnavailable {
        message: String,
    },
    /// 只暂停了云端句子（云端不可用或持续限流超出预算），本机句子照常合成；只通知一次。
    /// `detail` 是引擎给的中文原因；`limited_requests` 是本轮被限流的请求数（不可用时为 0）。
    /// 处理好后调 `resume()` 继续。
    CloudPaused {
        reason: CloudPauseReason,
        detail: String,
        limited_requests: u32,
    },
    /// 存放位置不可用（磁盘满、外置盘断开、只读）：循环已暂停，句子改回待合成、不计重试次数，
    /// 用户处理后调 `resume()` 继续。`message` 是可以直接显示的中文。
    /// `reopen` 为 true 时工程库的连接可能已经失效（外置盘断开过、库读不出来），要重新打开工程才能继续；
    /// 磁盘满时为 false。
    StorageUnavailable {
        message: String,
        reopen: bool,
    },
    /// 本书云端花费到了上限：循环已暂停（在飞的做完），提高上限后调 `resume()` 继续。
    /// 金额单位微元（百万分之一元）；`message` 是可以直接显示的中文。
    CloudSpendLimitReached {
        spent_micro: u64,
        limit_micro: u64,
        message: String,
    },
    /// 有句子要用云端声音，但“只用本机”已打开或没配置火山引擎：循环已暂停（只通知一次），
    /// 句子留在待合成。`segments` 是本书还没就绪、要用云端声音的句数。
    /// 换声音后调 `resume()`；改“只用本机”或火山配置要用新配置重启渲染器。
    CloudVoiceBlocked {
        segments: u32,
        message: String,
    },
    /// 有在飞请求，但超过阈值（max(6 × 最近耗时中位数, 2 分钟)，首句前 10 分钟）没有新完成的句子。
    /// 同一次卡住只发一次；之后有句子完成就算恢复。`since_ms` 是距上次进展的毫秒数。
    RenderStalled {
        since_ms: u64,
    },
    /// 没有可做的事了。
    Idle,
}

/// **线程约束**：`on_event` 在渲染器自己的线程上同步调用，必须立即返回；
/// 不要在里面调用渲染器的阻塞方法（会返回 `RenderError::Reentrant`）。
pub trait RenderListener: Send + Sync {
    fn on_event(&self, event: RenderEvent);
}
