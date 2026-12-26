// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试用的假 LLM：按脚本依次回应，记下每个请求。

#![allow(dead_code)]

pub mod reader;

use std::collections::VecDeque;
use std::sync::Mutex;

use aw_cloud::{LlmEngine, LlmError, LlmJsonRequest};

pub type Responder = Box<dyn Fn(&LlmJsonRequest) -> Result<String, LlmError> + Send + Sync>;

pub struct FakeLlm {
    script: Mutex<VecDeque<Responder>>,
    fallback: Option<Responder>,
    /// 判台词的请求。整理档案的请求单独记，免得影响按次数断言的测试。
    pub requests: Mutex<Vec<LlmJsonRequest>>,
    pub dossier: Mutex<Vec<LlmJsonRequest>>,
    dossier_reply: Option<Responder>,
}

/// schema 里要求的项数。
pub fn items_wanted(req: &LlmJsonRequest) -> usize {
    req.schema_json
        .split("\"minItems\":")
        .nth(1)
        .and_then(|s| s.split(',').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// 整理档案的默认回应：都不是角色，等于没有档案。
pub fn empty_dossier(req: &LlmJsonRequest) -> String {
    let n = items_wanted(req);
    let (key, item) = match req.schema_name.as_str() {
        "dossier_people" => (
            "people",
            r#"{"kind":"other","name":"无","aliases":[],"gender":"unknown","age":"unknown","description":""}"#,
        ),
        "dossier_links" => ("links", r#""different""#),
        _ => ("reveals", "[]"),
    };
    format!(r#"{{"{key}":[{}]}}"#, vec![item; n].join(","))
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
            dossier: Mutex::new(Vec::new()),
            dossier_reply: None,
        }
    }

    /// 自己回应整理档案的请求。
    pub fn with_dossier(mut self, f: Responder) -> Self {
        self.dossier_reply = Some(f);
        self
    }

    pub fn dossier_requests(&self) -> Vec<LlmJsonRequest> {
        self.dossier.lock().unwrap().clone()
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
        if req.schema_name.starts_with("dossier_") {
            self.dossier.lock().unwrap().push(req.clone());
            return match &self.dossier_reply {
                Some(f) => f(&req),
                None => Ok(empty_dossier(&req)),
            };
        }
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

// ---------- 项目与事件 ----------

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use aw_casting::{CastingEvent, CastingListener};

/// 建一本书：每章 `per_chapter` 句台词（“X说：“第i句。””交替两个人），可再加纯旁白章。
pub fn make_book(dir: &Path, chapters: usize, per_chapter: usize) -> PathBuf {
    let mut text = String::new();
    for c in 0..chapters {
        text.push_str(&format!("第{}章 第{}章\n\n", c + 1, c + 1));
        for i in 0..per_chapter {
            let who = if i % 2 == 0 { "林舟" } else { "苏晴" };
            text.push_str(&format!("{who}说：“第{c}章第{i}句话。”\n\n"));
        }
    }
    book_from_text(dir, &text)
}

pub fn book_from_text(dir: &Path, text: &str) -> PathBuf {
    let src = dir.join("书.txt");
    std::fs::write(&src, text).unwrap();
    let book = aw_import::open_source(&src).unwrap();
    let dest = dir.join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Flat,
        language: None,
    };
    aw_project::create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    dest
}

/// 把事件转进通道，测试里按需等待。
pub struct Events(pub Mutex<mpsc::Sender<CastingEvent>>);

impl CastingListener for Events {
    fn on_event(&self, e: CastingEvent) {
        let _ = self.0.lock().unwrap().send(e);
    }
}

pub fn events() -> (std::sync::Arc<Events>, mpsc::Receiver<CastingEvent>) {
    let (tx, rx) = mpsc::channel();
    (std::sync::Arc::new(Events(Mutex::new(tx))), rx)
}

/// 等到第一个终态事件（结束、暂停、取消）；返回途中收到的全部事件。
pub fn wait_terminal(rx: &mpsc::Receiver<CastingEvent>) -> Vec<CastingEvent> {
    let mut out = Vec::new();
    loop {
        let e = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("等事件超时");
        let done = !matches!(
            e,
            CastingEvent::Progress { .. } | CastingEvent::Dossier { .. }
        );
        out.push(e);
        if done {
            return out;
        }
    }
}

/// 永远不返回的引擎（测试暂停 / 取消在飞请求）。
pub struct HangingLlm;

#[async_trait::async_trait]
impl LlmEngine for HangingLlm {
    async fn complete_json(&self, _req: LlmJsonRequest) -> Result<String, LlmError> {
        futures::future::pending().await
    }
}
