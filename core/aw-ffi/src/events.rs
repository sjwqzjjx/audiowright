// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 核心推送给界面的事件。Swift 实现监听器后注册，自己切到 MainActor 再更新界面。

/// 云端暂停的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CloudPauseReason {
    /// 凭据错、服务不可用、连不上等。
    Unavailable,
    /// 持续限流，超出限流预算。
    RateLimited,
}

impl From<aw_render::CloudPauseReason> for CloudPauseReason {
    fn from(r: aw_render::CloudPauseReason) -> Self {
        match r {
            aw_render::CloudPauseReason::Unavailable => Self::Unavailable,
            aw_render::CloudPauseReason::RateLimited => Self::RateLimited,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CoreEvent {
    /// 过时：只由 `render_batch` 使用（M0/M1 测试），新代码用 `Renderer` 的事件。
    SegmentDone { index: u32, duration_ms: u32 },
    /// 过时：只由 `render_batch` 使用。
    SegmentFailed { index: u32, message: String },
    /// 过时：只由 `render_batch` 使用。
    SegmentCancelled { index: u32 },
    /// 渲染器：一句提交给引擎。
    SegmentStarted { segment_id: i64, chapter_id: i64 },
    /// 渲染器：一句就绪。`cached` 表示没有调用引擎（缓存命中、停顿句、空白句）。
    SegmentReady {
        segment_id: i64,
        chapter_id: i64,
        duration_ms: u32,
        cached: bool,
    },
    /// 渲染器：一句失败（设计里叫 SegmentFailed，与上面的旧变体重名，所以改名）。
    /// `will_retry` 为 false 时句子已标为 Failed。
    SegmentRenderFailed {
        segment_id: i64,
        chapter_id: i64,
        message: String,
        will_retry: bool,
    },
    /// 渲染器：一章全部就绪。
    ChapterReady { chapter_id: i64 },
    /// 渲染器：队列进度，至多每 250 ms 一次。
    Progress {
        queued_segments: u32,
        ready_segments: u32,
        failed_segments: u32,
    },
    /// 渲染器：本机引擎不可用（或项目读写失败），循环已暂停，调 `resume()` 继续。
    EngineUnavailable { message: String },
    /// 渲染器：只暂停了云端句子（云端不可用或持续限流超出预算），本机句子照常合成；只通知一次。
    /// `detail` 是引擎给的中文原因；`limited_requests` 是本轮被限流的请求数（不可用时为 0）。
    /// 处理好后调 `resume()` 继续。
    CloudPaused {
        reason: CloudPauseReason,
        detail: String,
        limited_requests: u32,
    },
    /// 渲染器：存放位置不可用（磁盘满、外置盘断开、只读），循环已暂停，句子不计失败；
    /// 用户处理后调 `resume()` 继续。`message` 是中文，可以直接显示。
    /// `reopen` 为 true 时工程库的连接可能已经失效（外置盘断开过、库读不出来），要重新打开工程才能继续。
    StorageUnavailable { message: String, reopen: bool },
    /// 渲染器：本书云端花费到了上限，循环已暂停（在飞的做完）。提高上限
    /// （`Project.set_cloud_spend_limit`）后调 `resume()` 继续。金额单位微元（百万分之一元）；
    /// `message` 是中文，可以直接显示。
    CloudSpendLimitReached {
        spent_micro_yuan: u64,
        limit_micro_yuan: u64,
        message: String,
    },
    /// 渲染器：有句子要用云端声音，但“只用本机”已打开或没配置火山引擎。渲染已暂停（只通知一次），
    /// 句子留在待合成；`segments` 是本书待合成的云端句数，`message` 是可以直接显示的中文。
    /// 换成本机声音后 `resume()`；改“只用本机”或火山配置要用新配置重启渲染器。
    CloudVoiceBlocked { segments: u32, message: String },
    /// 渲染器：有在飞请求，但超过阈值（max(6 × 最近耗时中位数, 2 分钟)，首句前 10 分钟）
    /// 没有新完成的句子。同一次卡住只发一次；`since_ms` 是距上次进展的毫秒数。
    /// 界面提示并提供“导出诊断包”；之后收到 SegmentReady / SegmentRenderFailed 即恢复。
    RenderStalled { since_ms: u64 },
    /// 渲染器：没有可做的事了。
    Idle,
}

/// `render_batch`：每句结束（完成、失败或取消）时恰好推送一个事件，返回值是最终状态。
/// `Renderer`：推送上面标“渲染器”的事件。
///
/// **线程约束**：`on_event` 在驱动渲染的那个线程（`Renderer` 是它自己的渲染线程）上同步调用，必须立即返回。
/// 不要在里面阻塞（例如 `DispatchQueue.main.sync`），需要更新界面时自己派发到 `MainActor`。
/// 可以在回调里调用 `CancelToken::cancel()` 和 `Renderer` 的非阻塞方法；
/// `Renderer` 的阻塞方法（enqueue_*、regenerate、gc_cache）在回调里调用会返回 `Reentrant` 错误。
#[uniffi::export(with_foreign)]
pub trait CoreEventListener: Send + Sync {
    fn on_event(&self, event: CoreEvent);
}
