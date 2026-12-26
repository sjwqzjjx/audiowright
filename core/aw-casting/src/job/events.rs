// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角任务推送的事件（设计 §3.4）。

/// 最近识别出的一句：说话人（未知时为“未知”/“Unknown”）和台词前 30 个字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentLine {
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CastingEvent {
    /// 第一步：认识全书人物。`total` 为 0 表示正在本机扫描，否则是整理请求的进度；
    /// `people` 是目前认出的人数。
    Dossier { done: u32, total: u32, people: u32 },
    /// 第二步：判断台词。每完成一批推送一次；`recent` 是本批最后至多 5 句台词。
    Progress {
        done_batches: u32,
        total_batches: u32,
        recent: Vec<RecentLine>,
    },
    /// 任务已暂停（用户暂停、网络错误、LLM 输出不合格……），已完成批的结果保留，可以续跑。
    Paused { reason: String },
    /// 全部跑完，等待审核。
    ReadyForReview {
        new_characters: u32,
        merge_suggestions: u32,
    },
    /// 已取消，草稿已清空。
    Cancelled,
}

/// **线程约束**：`on_event` 在选角任务自己的线程上同步调用，必须立即返回。
pub trait CastingListener: Send + Sync {
    fn on_event(&self, event: CastingEvent);
}
