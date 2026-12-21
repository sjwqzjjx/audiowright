// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角评测的 FFI 入口（设计 §3.7）：让 App 用本机推理服务里的 LLM（`XpcLlmEngine`）
//! 跑和 `cargo run -p aw-casting --example eval` 同一套样例、同一套口径。只给测试和验收用。

use std::path::PathBuf;
use std::sync::Arc;

use aw_casting::eval::{Scoring, load_fixtures, run_fixture, score, score_with};

use crate::llm::{LlmEngine, LlmError, ToCore};

/// 一段样例的评测结果。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CastingEvalItem {
    /// 样例 id，如 `zh-01`。
    pub id: String,
    /// 严格口径（正式，别名严格匹配）命中的台词数。
    pub strict_hits: u32,
    /// 参考口径（名字变体）命中的台词数。
    pub variant_hits: u32,
    /// 台词总数。
    pub total: u32,
    /// 这一段失败（LLM 输出不合格、网络等）时的原因；失败段的命中按 0 计。
    pub error: Option<String>,
}

/// 按顺序跑 `fixtures_dir` 里 id 以 `only` 开头的样例（`only` 为空跑全部）。
/// 读不了样例目录时报 `Other`；单段失败记在该段的 `error` 里，不中断。
#[uniffi::export(async_runtime = "tokio")]
pub async fn casting_eval_fixtures(
    fixtures_dir: String,
    only: Option<String>,
    engine: Arc<dyn LlmEngine>,
) -> Result<Vec<CastingEvalItem>, LlmError> {
    let fixtures = load_fixtures(&PathBuf::from(fixtures_dir))
        .map_err(|message| LlmError::Other { message })?;
    let engine = ToCore(engine);
    let mut out = Vec::new();
    for f in fixtures
        .iter()
        .filter(|f| only.as_deref().is_none_or(|o| f.id.starts_with(o)))
    {
        let (_, total) = score(f, &[]);
        let item = match run_fixture(&engine, f).await {
            Ok(pred) => CastingEvalItem {
                id: f.id.clone(),
                strict_hits: score(f, &pred).0,
                variant_hits: score_with(f, &pred, Scoring::Variant).0,
                total,
                error: None,
            },
            Err(e) => CastingEvalItem {
                id: f.id.clone(),
                strict_hits: 0,
                variant_hits: 0,
                total,
                error: Some(e.to_string()),
            },
        };
        out.push(item);
    }
    Ok(out)
}
