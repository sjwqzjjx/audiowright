// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试用的假 LLM：按脚本依次回应，记下每个请求。

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::Mutex;

use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};

pub type Responder = Box<dyn Fn(&LlmJsonRequest) -> Result<String, LlmError> + Send + Sync>;

pub struct FakeLlm {
    script: Mutex<VecDeque<Responder>>,
    fallback: Option<Responder>,
    pub requests: Mutex<Vec<LlmJsonRequest>>,
}

impl FakeLlm {
    pub fn scripted(replies: Vec<Result<String, LlmError>>) -> Self {
        let script = replies
            .into_iter()
            .map(|r| Box::new(move |_: &LlmJsonRequest| r.clone()) as Responder)
            .collect();
        Self {
            script: Mutex::new(script),
            fallback: None,
            requests: Mutex::new(Vec::new()),
        }
    }

    /// 脚本用完后用 `f` 回应。
    pub fn with_fallback(mut self, f: Responder) -> Self {
        self.fallback = Some(f);
        self
    }

    pub fn requests(&self) -> Vec<LlmJsonRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl LlmEngine for FakeLlm {
    async fn complete_json(&self, req: LlmJsonRequest) -> Result<String, LlmError> {
        self.requests.lock().unwrap().push(req.clone());
        let next = self.script.lock().unwrap().pop_front();
        match (next, &self.fallback) {
            (Some(f), _) => f(&req),
            (None, Some(f)) => f(&req),
            (None, None) => Err(LlmError::Other("脚本用完了".into())),
        }
    }
}

/// 第 1 步的回应：给出这些角色。
pub fn roster_json(names: &[&str]) -> String {
    let items: Vec<String> = names
        .iter()
        .map(|n| {
            format!(
                r#"{{"name":"{n}","aliases":[],"gender":"male","age":"adult","description":""}}"#
            )
        })
        .collect();
    format!(r#"{{"characters":[{}]}}"#, items.join(","))
}

/// 第 2 步的回应：按顺序给出说话人。
pub fn lines_json(speakers: &[&str]) -> String {
    let items: Vec<String> = speakers
        .iter()
        .map(|s| {
            format!(r#"{{"speaker":"{s}","emotion":"neutral","intensity":0.5,"confidence":0.9}}"#)
        })
        .collect();
    format!(r#"{{"lines":[{}]}}"#, items.join(","))
}

/// 通用回应：第 1 步回 `names`，第 2 步把每句都判给 `names[0]`（按 schema 里的句数）。
pub fn auto_responder(names: &'static [&'static str]) -> Responder {
    Box::new(move |req: &LlmJsonRequest| {
        if req.schema_json.contains("\"characters\"") {
            return Ok(roster_json(names));
        }
        let n: usize = req
            .schema_json
            .split("\"minItems\":")
            .nth(1)
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Ok(lines_json(&vec![names[0]; n]))
    })
}
