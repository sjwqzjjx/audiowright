// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 项目内分层缓存。清单绑定实际句子和草稿，模型结果只绑定输入内容，撤销重建句子也能复用。

use aw_cloud::LlmJsonRequest;
use aw_project::{Project, ProjectError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;

/// 两个独立域的内容指纹。标准库算法升级最多造成未命中。
pub(crate) fn digest(value: impl Hash) -> String {
    let part = |domain: u8| {
        let mut h = DefaultHasher::new();
        domain.hash(&mut h);
        value.hash(&mut h);
        h.finish()
    };
    format!("{:016x}{:016x}", part(1), part(2))
}

pub(super) fn pipeline_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        digest([
            include_str!("../prompt.rs"),
            include_str!("../schema.rs"),
            include_str!("../step.rs"),
            include_str!("../step/open.rs"),
            include_str!("../step/settle.rs"),
            include_str!("../scene.rs"),
            include_str!("../dossier/cast.rs"),
            include_str!("../roster/generic.rs"),
            include_str!("../roster/identity.rs"),
            include_str!("../retelling.rs"),
            include_str!("../scene/review.rs"),
            include_str!("../batch.rs"),
            include_str!("../prepare.rs"),
            include_str!("../line.rs"),
            include_str!("../roster.rs"),
            include_str!("../rules/mod.rs"),
            include_str!("../rules/en.rs"),
            include_str!("../rules/zh.rs"),
            include_str!("../rules/zh_words.rs"),
        ])
    })
}

pub(crate) struct BatchCache<'a> {
    pub project: &'a Project,
    pub input: &'a str,
}

impl BatchCache<'_> {
    pub fn key(&self, req: &LlmJsonRequest) -> String {
        digest((
            self.input,
            &req.system,
            &req.user,
            &req.schema_name,
            &req.schema_json,
            req.max_tokens,
            req.temperature.to_bits(),
            req.seed,
            req.quick,
        ))
    }
    pub fn read(&self, stage: &str, key: &str) -> Result<Option<String>, ProjectError> {
        Ok(self
            .project
            .casting_cached_result(stage, key)?
            .filter(|(raw, sum)| digest((key, raw.as_str())) == *sum)
            .map(|(raw, _)| raw))
    }
    pub fn write(&self, stage: &str, key: &str, raw: &str) -> Result<(), ProjectError> {
        self.project
            .cache_casting_result(stage, key, raw, &digest((key, raw)))
    }
}

/// 每批只保留数值。时间按毫秒记录，重试耗时包含在该步骤总时间里。
#[derive(Debug, Clone, Default)]
pub struct BatchMetrics {
    pub chapter_id: i64,
    pub batch_no: u32,
    pub queue_ms: u64,
    pub roster_ms: u64,
    pub line_ms: u64,
    pub review_ms: u64,
    pub retry_ms: u64,
    pub write_ms: u64,
    pub roster_requests: u32,
    pub line_requests: u32,
    pub review_requests: u32,
    pub retries: u32,
    pub splits: u32,
    pub roster_hits: u32,
    pub line_hits: u32,
    pub input_chars: u64,
    pub output_chars: u64,
    pub character_writes: u32,
    pub completed: bool,
    pub restored: bool,
    pub service: aw_cloud::LlmMetrics,
}
