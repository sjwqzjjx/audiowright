// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 多引擎路由与云端花费（设计 §4、§6）：本机引擎 + 可选的云端引擎，各自并发上限；
//! “只用本机”或没配云端时遇到云端句整体暂停一次；按字符数 × 单价计费，每本书有花费上限。

use std::sync::Arc;

use std::time::Instant;

use crate::engine::Synth;
use crate::key::{BookVoices, EngineKind};
use crate::throttle::{CloudThrottle, RateLimitPolicy};

/// 云端并发默认值（火山引擎）。
pub const DEFAULT_CLOUD_CONCURRENCY: u32 = 4;

/// 云端引擎的配置。默认：没有云端引擎。
#[derive(Clone, Default)]
pub struct CloudOptions {
    /// 火山引擎（`volc:` 前缀的声音）。None：遇到云端句时整体暂停一次并说明原因。
    pub engine: Option<Arc<dyn Synth>>,
    /// 云端同时在飞的请求数，0 取默认 4。
    pub concurrency: u32,
    /// 只用本机：云端句一律不合成（遇到时整体暂停一次并说明原因）。
    pub local_only: bool,
    /// 单价：微元（百万分之一元）/ 万字符。0 表示不计费。
    pub price_micro_per_10k_chars: u64,
    /// 云端限流的退避与预算。
    pub rate_limit: RateLimitPolicy,
}

impl std::fmt::Debug for CloudOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudOptions")
            .field("engine", &self.engine.is_some())
            .field("concurrency", &self.concurrency)
            .field("local_only", &self.local_only)
            .field("price_micro_per_10k_chars", &self.price_micro_per_10k_chars)
            .field("rate_limit", &self.rate_limit)
            .finish()
    }
}

/// 一句的云端费用（微元），向上取整：`ceil(字符数 × 单价 / 10000)`。字符数按 Unicode 标量计。
pub fn cloud_cost_micro(chars: u64, price_micro_per_10k_chars: u64) -> u64 {
    let total = u128::from(chars) * u128::from(price_micro_per_10k_chars);
    u64::try_from(total.div_ceil(10_000)).unwrap_or(u64::MAX)
}

/// 计费用的字符数。
pub fn billable_chars(text: &str) -> u64 {
    text.chars().count() as u64
}

/// 渲染器手里的引擎与上限。
pub(crate) struct Engines {
    pub local: Arc<dyn Synth>,
    pub local_limit: usize,
    pub cloud: Option<Arc<dyn Synth>>,
    pub local_only: bool,
    pub price: u64,
    /// 云端限流退避与暂停（只影响云端通道）。
    pub throttle: CloudThrottle,
}

impl Engines {
    pub fn new(local: Arc<dyn Synth>, local_concurrency: u32, cloud: CloudOptions) -> Self {
        let lanes = |n: u32| usize::try_from(n.max(1)).unwrap_or(1);
        let cloud_n = if cloud.concurrency == 0 {
            DEFAULT_CLOUD_CONCURRENCY
        } else {
            cloud.concurrency
        };
        let cloud_limit = lanes(cloud_n);
        Self {
            local,
            local_limit: lanes(local_concurrency),
            cloud: cloud.engine,
            throttle: CloudThrottle::new(cloud.rate_limit, cloud_limit),
            local_only: cloud.local_only,
            price: cloud.price_micro_per_10k_chars,
        }
    }

    /// 云端引擎能不能用：配置了火山引擎且没开“只用本机”。
    pub fn cloud_usable(&self) -> bool {
        self.cloud.is_some() && !self.local_only
    }

    /// 并发上限；用不了的云端引擎按 0 算（永远没有空位），限流退避或暂停中也按 0 算。
    pub fn limit(&self, kind: EngineKind) -> usize {
        match kind {
            EngineKind::Local => self.local_limit,
            EngineKind::Volc if self.cloud_usable() => self.throttle.limit(Instant::now()),
            EngineKind::Volc => 0,
        }
    }

    /// 这类句子被设置拦下（云端声音但云端用不了）。
    pub fn blocked(&self, kind: EngineKind) -> bool {
        kind == EngineKind::Volc && !self.cloud_usable()
    }

    /// 云端句被拦下时的中文原因（`count` 是本书待合成的云端句数）。
    pub fn blocked_message(&self, count: u32) -> String {
        if self.local_only {
            format!(
                "本书有 {count} 句使用云端声音，但已开启“只用本机”，渲染已暂停：\
                 把这些句子换成本机声音后点“继续”，或关闭“只用本机”"
            )
        } else {
            format!(
                "本书有 {count} 句使用云端声音，但未配置火山引擎，渲染已暂停：\
                 在设置里配置火山引擎，或把这些句子换成本机声音后点“继续”"
            )
        }
    }

    pub fn engine(&self, kind: EngineKind) -> Option<&Arc<dyn Synth>> {
        match kind {
            EngineKind::Local => Some(&self.local),
            EngineKind::Volc => self.cloud.as_ref(),
        }
    }

    /// 窗口：一次看这么多待合成句，保证两个引擎都有机会被填满。
    pub fn window(&self) -> u32 {
        let n = self.limit(EngineKind::Local) + self.limit(EngineKind::Volc);
        u32::try_from(n * 2 + 1).unwrap_or(u32::MAX)
    }
}

/// 估算整书云端费用的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EstimateOptions {
    /// 渲染器配置的默认声音（句子、角色、书都没设时用）。
    pub voice_id_default: String,
    pub price_micro_per_10k_chars: u64,
}

/// 整书还要花的云端费用：朗读章里还没就绪、解析出来用云端声音的句子。
/// 不探测缓存（缓存命中实际不收费），所以是上限估计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CloudEstimate {
    pub segments: u32,
    pub chars: u64,
    pub cost_micro: u64,
}

pub fn estimate_cloud_cost(
    project: &aw_project::Project,
    opts: &EstimateOptions,
) -> Result<CloudEstimate, aw_project::ProjectError> {
    let book = project.default_voice_id()?;
    let mut est = CloudEstimate::default();
    for_each_cloud_unready(project, book.as_deref(), &opts.voice_id_default, |text| {
        let chars = billable_chars(text);
        est.segments = est.segments.saturating_add(1);
        est.chars = est.chars.saturating_add(chars);
        est.cost_micro = est
            .cost_micro
            .saturating_add(cloud_cost_micro(chars, opts.price_micro_per_10k_chars));
    })?;
    Ok(est)
}

/// 本书还没就绪、解析出来用云端声音的句数。
pub(crate) fn count_cloud_unready(
    project: &aw_project::Project,
    book: Option<&str>,
    fallback: &str,
) -> Result<u32, aw_project::ProjectError> {
    let mut n = 0u32;
    for_each_cloud_unready(project, book, fallback, |_| n = n.saturating_add(1))?;
    Ok(n)
}

/// 朗读章里还没就绪、非空白、解析出来用云端声音的句子（传入要念的文本）。
fn for_each_cloud_unready(
    project: &aw_project::Project,
    book: Option<&str>,
    fallback: &str,
    mut f: impl FnMut(&str),
) -> Result<(), aw_project::ProjectError> {
    let voices = BookVoices {
        single: project.narration_mode()? == aw_project::NarrationMode::Single,
        book,
        fallback,
    };
    project.for_each_unready_voice_row(&mut |row| {
        if row.text_spoken.trim().is_empty() {
            return;
        }
        let (_, kind) = voices.route(
            row.voice_override.as_deref(),
            row.character_voice.as_deref(),
            row.is_narrator,
        );
        if kind == EngineKind::Volc {
            f(&row.text_spoken);
        }
    })
}

/// 重新合成一句时实际会用的声音和云端费用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentVoice {
    pub voice_id: String,
    pub cloud: bool,
    /// 计费字数；本机声音、停顿和空白句为 0。
    pub billed_chars: u64,
    pub cost_micro: u64,
}

/// 只看声音和字数，不看缓存、是否就绪、“只用本机”：重新合成会换种子，云端句一定再次计费。
pub fn segment_voice(
    project: &aw_project::Project,
    segment_id: i64,
    opts: &EstimateOptions,
) -> Result<SegmentVoice, aw_project::ProjectError> {
    let c = project.candidate(segment_id)?;
    let book = project.default_voice_id()?;
    let voices = BookVoices {
        single: project.narration_mode()? == aw_project::NarrationMode::Single,
        book: book.as_deref(),
        fallback: &opts.voice_id_default,
    };
    let (voice_id, kind) = voices.route(
        c.voice_override.as_deref(),
        c.character_voice.as_deref(),
        c.is_narrator,
    );
    let silent = c.kind == aw_project::SegmentKind::Pause || c.text_spoken.trim().is_empty();
    let cloud = kind == EngineKind::Volc && !silent;
    let billed_chars = if cloud {
        billable_chars(&c.text_spoken)
    } else {
        0
    };
    Ok(SegmentVoice {
        voice_id,
        cloud,
        billed_chars,
        cost_micro: cloud_cost_micro(billed_chars, opts.price_micro_per_10k_chars),
    })
}
