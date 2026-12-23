// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端 FFI 测试的共用部分：假本机引擎、钥匙串、事件记录、建项目、火山配置（本地假服务器）。

#![allow(dead_code)]

#[path = "../../../aw-cloud/tests/common/mod.rs"]
pub mod fake_http;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aw_ffi::{
    AgeGroup, CloudRenderOptions, CoreEvent, CoreEventListener, Emotion, EngineError, Gender,
    Project, Renderer, RendererConfig, SecretStore, SegmentKind, TtsAudio, TtsEngine, TtsRequest,
    VolcTtsConfig,
};
use fake_http::{FakeServer, Reply};

pub const VOLC: &str = "volc:BV700_streaming";

#[derive(Default)]
pub struct FakeTts {
    pub requests: Mutex<Vec<TtsRequest>>,
}

#[async_trait::async_trait]
impl TtsEngine for FakeTts {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError> {
        self.requests.lock().unwrap().push(req);
        Ok(TtsAudio::from_samples(24_000, "fake-small", &[0.1; 2400]))
    }
}

pub struct Secrets(pub HashMap<String, String>);

impl SecretStore for Secrets {
    fn get_secret(&self, name: String) -> Option<String> {
        self.0.get(&name).cloned()
    }
}

pub fn secrets() -> Arc<Secrets> {
    Arc::new(Secrets(HashMap::from([
        ("volc.appid".to_string(), "test-appid".to_string()),
        ("volc.access_token".to_string(), "test-token".to_string()),
    ])))
}

#[derive(Default)]
pub struct Events {
    pub list: Mutex<Vec<CoreEvent>>,
    pub cv: Condvar,
}

impl CoreEventListener for Events {
    fn on_event(&self, event: CoreEvent) {
        self.list.lock().unwrap().push(event);
        self.cv.notify_all();
    }
}

impl Events {
    pub fn wait(&self, what: &str, pred: impl Fn(&[CoreEvent]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut list = self.list.lock().unwrap();
        while !pred(&list) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "等待超时：{what}；{:?}", *list);
            list = self.cv.wait_timeout(list, left).unwrap().0;
        }
    }
}

pub fn make_project(dir: &std::path::Path, text: &str) -> Arc<Project> {
    let src = dir.join("书.txt");
    std::fs::write(&src, text).unwrap();
    let book = aw_import::open_source(&src).unwrap();
    let dest = dir.join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Flat,
        language: None,
    };
    aw_project::create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    Project::open(dest.to_string_lossy().into_owned()).unwrap()
}

pub fn config() -> RendererConfig {
    RendererConfig {
        concurrency: 2,
        voice_id_default: "qwen3:vivian".into(),
        lookahead: 8,
        model_profile: "fake-small".into(),
        clone_model_profile: None,
        held_cloud: Vec::new(),
        start_paused: false,
        cloud_paused: false,
    }
}

/// 第 1 章：标题 + 一句台词（张三，生气 0.9）。返回 (章 id, 台词 id, 张三 id)。
pub fn dialogue_project(dir: &std::path::Path) -> (Arc<Project>, i64, i64, i64) {
    let project = make_project(dir, "第1章 标题\n\u{3000}\u{3000}他说：“你给我出去！”\n");
    let ch = project.chapters().unwrap()[0].id;
    let line = project
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap()
        .id;
    project
        .set_narration_mode(aw_ffi::NarrationMode::Multi)
        .unwrap();
    let he = project
        .add_character("张三".into(), Gender::Male, AgeGroup::Adult)
        .unwrap();
    project.set_segment_speaker(line, he).unwrap();
    project
        .set_segment_emotion(line, Emotion::Angry, 0.9)
        .unwrap();
    (project, ch, line, he)
}

pub fn success_reply() -> Reply {
    let path = format!(
        "{}/../aw-cloud/tests/fixtures/volc/success.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    Reply::json(200, &v["body"].to_string())
}

pub fn volc_config(server: &FakeServer) -> VolcTtsConfig {
    VolcTtsConfig {
        endpoint: format!("{}/tts", server.base_url),
        cluster: "volcano_tts".into(),
        app_id_secret_name: "volc.appid".into(),
        token_secret_name: "volc.access_token".into(),
        concurrency: 4,
        timeout_ms: 5000,
        speed_ratio: 1.0,
    }
}

/// 只用回环服务器，经过公开的 FFI 构造与调度入口，费用上限刚够一次。
pub fn replay(
    dir: &std::path::Path,
    server: &FakeServer,
) -> (Arc<Project>, Arc<Renderer>, Arc<Events>, i64, u64) {
    let (project, _, id, he) = dialogue_project(dir);
    project.set_character_voice(he, Some(VOLC.into())).unwrap();
    let chars = project.segment(id).unwrap().text_spoken.chars().count() as u64;
    project.set_cloud_spend_limit(Some(chars)).unwrap();
    let (r, events) = restart(&project, server);
    r.enqueue_preview(vec![id]);
    (project, r, events, id, chars)
}

pub fn restart(project: &Arc<Project>, server: &FakeServer) -> (Arc<Renderer>, Arc<Events>) {
    let events = Arc::new(Events::default());
    let r = Renderer::start_with_cloud(
        project.clone(),
        Arc::new(FakeTts::default()),
        events.clone(),
        config(),
        CloudRenderOptions {
            volc: Some(volc_config(server)),
            local_only: false,
            price_micro_yuan_per_10k_chars: 10_000,
        },
        secrets(),
    )
    .unwrap();
    (r, events)
}
