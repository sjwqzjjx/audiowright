// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 多引擎路由与云端花费（设计 §4、§6）：本机引擎 + 可选的云端引擎，各自并发上限；
//! “只用本机”时云端句不合成；按字符数 × 单价计费，每本书有花费上限。

use std::sync::Arc;

use crate::engine::Synth;
use crate::key::EngineKind;

/// 云端并发默认值（火山引擎）。
pub const DEFAULT_CLOUD_CONCURRENCY: u32 = 4;

/// 云端引擎的配置。默认：没有云端引擎。
#[derive(Clone, Default)]
pub struct CloudOptions {
    /// 火山引擎（`volc:` 前缀的声音）。None：云端句直接失败并说明原因。
    pub engine: Option<Arc<dyn Synth>>,
    /// 云端同时在飞的请求数，0 取默认 4。
    pub concurrency: u32,
    /// 只用本机：云端句一律不合成（失败并说明原因）。
    pub local_only: bool,
    /// 单价：微元（百万分之一元）/ 万字符。0 表示不计费。
    pub price_micro_per_10k_chars: u64,
}

impl std::fmt::Debug for CloudOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudOptions")
            .field("engine", &self.engine.is_some())
            .field("concurrency", &self.concurrency)
            .field("local_only", &self.local_only)
            .field("price_micro_per_10k_chars", &self.price_micro_per_10k_chars)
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
    pub cloud_limit: usize,
    pub local_only: bool,
    pub price: u64,
}

impl Engines {
    pub fn new(local: Arc<dyn Synth>, local_concurrency: u32, cloud: CloudOptions) -> Self {
        let lanes = |n: u32| usize::try_from(n.max(1)).unwrap_or(1);
        let cloud_n = if cloud.concurrency == 0 {
            DEFAULT_CLOUD_CONCURRENCY
        } else {
            cloud.concurrency
        };
        Self {
            local,
            local_limit: lanes(local_concurrency),
            cloud: cloud.engine,
            cloud_limit: lanes(cloud_n),
            local_only: cloud.local_only,
            price: cloud.price_micro_per_10k_chars,
        }
    }

    pub fn limit(&self, kind: EngineKind) -> usize {
        match kind {
            EngineKind::Local => self.local_limit,
            EngineKind::Volc => self.cloud_limit,
        }
    }

    /// 这句云端句为什么不能合成（只用本机 / 没配置火山引擎）；能合成时 None。
    pub fn cloud_blocked(&self, voice: &str) -> Option<String> {
        if self.local_only {
            return Some(format!(
                "“只用本机”已打开，不能用火山引擎声音（{voice}）合成：请换成本机声音或关闭“只用本机”"
            ));
        }
        if self.cloud.is_none() {
            return Some(format!(
                "没有配置火山引擎，不能用云端声音（{voice}）合成：请在设置里填写火山引擎凭据或换成本机声音"
            ));
        }
        None
    }

    pub fn engine(&self, kind: EngineKind) -> Option<&Arc<dyn Synth>> {
        match kind {
            EngineKind::Local => Some(&self.local),
            EngineKind::Volc => self.cloud.as_ref(),
        }
    }

    /// 窗口：一次看这么多待合成句，保证两个引擎都有机会被填满。
    pub fn window(&self) -> u32 {
        u32::try_from((self.local_limit + self.cloud_limit) * 2 + 1).unwrap_or(u32::MAX)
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
    use crate::key::{VoiceSources, engine_for_voice, resolve_segment_voice};
    let book = project.default_voice_id()?;
    let mut est = CloudEstimate::default();
    project.for_each_unready_voice_row(&mut |row| {
        if row.text_spoken.trim().is_empty() {
            return;
        }
        let voice = resolve_segment_voice(&VoiceSources {
            segment_override: row.voice_override.as_deref(),
            character: row.character_voice.as_deref(),
            is_narrator: row.is_narrator,
            book: book.as_deref(),
            fallback: &opts.voice_id_default,
        });
        if engine_for_voice(&voice) == EngineKind::Volc {
            let chars = billable_chars(&row.text_spoken);
            est.segments = est.segments.saturating_add(1);
            est.chars = est.chars.saturating_add(chars);
            est.cost_micro = est
                .cost_micro
                .saturating_add(cloud_cost_micro(chars, opts.price_micro_per_10k_chars));
        }
    })?;
    Ok(est)
}
