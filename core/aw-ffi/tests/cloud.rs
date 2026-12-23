// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI：情绪指令透传给外部引擎；带火山引擎启动渲染器（本地假服务器回放，不发真实请求）；
//! 单句换声音、整书费用估算、花费上限事件、试听用的火山引擎。
//! 计费、拒绝、退避、取消和核账见 cloud_billing.rs。

mod cloud_common;

use std::sync::Arc;

use aw_ffi::{
    CloudRenderOptions, CoreEvent, EngineError, Renderer, TtsRequest, VolcTtsConfig,
    format_micro_yuan, volc_default_price_micro_yuan_per_10k_chars, volc_tts_engine,
};

use cloud_common::fake_http::FakeServer;
use cloud_common::*;

#[test]
fn instruct_reaches_foreign_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (project, ch, _, _) = dialogue_project(dir.path());
    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let r = Renderer::start(project.clone(), engine.clone(), events.clone(), config()).unwrap();
    r.enqueue_chapter(ch).unwrap();
    events.wait("章就绪", |e| {
        e.contains(&CoreEvent::ChapterReady { chapter_id: ch })
    });
    futures::executor::block_on(r.shutdown());
    let reqs = engine.requests.lock().unwrap().clone();
    let instructs: Vec<_> = reqs.iter().filter_map(|q| q.instruct.clone()).collect();
    assert_eq!(
        instructs,
        vec![
            aw_render::emotion_instruct(aw_project::Emotion::Angry, 0.9, aw_text::Lang::Zh)
                .unwrap()
                .to_string()
        ]
    );
}

#[test]
fn renderer_routes_volc_voice_to_cloud_and_records_spend() {
    let dir = tempfile::tempdir().unwrap();
    let (project, ch, line, he) = dialogue_project(dir.path());
    project.set_character_voice(he, Some(VOLC.into())).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![success_reply()]));
    let price = volc_default_price_micro_yuan_per_10k_chars();
    assert!(price > 0);
    let est = project
        .estimate_cloud_cost("qwen3:vivian".into(), price)
        .unwrap();
    assert_eq!(est.segments, 1);
    let spoken = project.segment(line).unwrap().text_spoken;
    assert_eq!(est.chars, spoken.chars().count() as u64);
    assert!(est.cost_micro_yuan > 0);

    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let cloud = CloudRenderOptions {
        volc: Some(volc_config(&server)),
        local_only: false,
        price_micro_yuan_per_10k_chars: price,
    };
    let r = Renderer::start_with_cloud(
        project.clone(),
        engine.clone(),
        events.clone(),
        config(),
        cloud,
        secrets(),
    )
    .unwrap();
    r.enqueue_chapter(ch).unwrap();
    events.wait("章就绪", |e| {
        e.contains(&CoreEvent::ChapterReady { chapter_id: ch })
    });
    futures::executor::block_on(r.shutdown());

    // 台词走了火山（带情绪参数），本机只合成标题和旁白
    let bodies = server.bodies();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["audio"]["voice_type"], "BV700_streaming");
    assert_eq!(bodies[0]["audio"]["emotion"], "angry");
    let local = engine.requests.lock().unwrap().clone();
    assert!(!local.is_empty());
    assert!(local.iter().all(|q| q.text != spoken && q.voice_id != VOLC));
    assert!(project.segment_audio_path(line).unwrap().is_some());
    let spend = project.cloud_spend().unwrap();
    assert_eq!(spend.spent_micro_yuan, est.cost_micro_yuan);
    assert_eq!(spend.limit_micro_yuan, None);
    assert_eq!(
        project
            .estimate_cloud_cost("qwen3:vivian".into(), price)
            .unwrap()
            .segments,
        0
    );
}

#[test]
fn spend_limit_event_through_ffi() {
    let dir = tempfile::tempdir().unwrap();
    let (project, ch, line, _) = dialogue_project(dir.path());
    assert_eq!(
        project
            .set_segment_voice_override(line, Some(VOLC.into()))
            .unwrap(),
        1
    );
    assert_eq!(
        project.segment(line).unwrap().voice_override.as_deref(),
        Some(VOLC)
    );
    project.set_cloud_spend_limit(Some(1)).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![success_reply()]));
    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let cloud = CloudRenderOptions {
        volc: Some(volc_config(&server)),
        local_only: false,
        price_micro_yuan_per_10k_chars: volc_default_price_micro_yuan_per_10k_chars(),
    };
    let r = Renderer::start_with_cloud(
        project.clone(),
        engine,
        events.clone(),
        config(),
        cloud,
        secrets(),
    )
    .unwrap();
    r.enqueue_chapter(ch).unwrap();
    events.wait("花费上限", |e| {
        e.iter()
            .any(|e| matches!(e, CoreEvent::CloudSpendLimitReached { .. }))
    });
    futures::executor::block_on(r.shutdown());
    assert!(server.requests().is_empty());
    let message = events
        .list
        .lock()
        .unwrap()
        .iter()
        .find_map(|e| match e {
            CoreEvent::CloudSpendLimitReached {
                limit_micro_yuan,
                message,
                ..
            } => Some((*limit_micro_yuan, message.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(message.0, 1);
    assert!(message.1.contains("上限"));
    project.reset_cloud_spent().unwrap();
    assert_eq!(format_micro_yuan(1_234_567), "¥1.23");
}

#[test]
fn bad_volc_endpoint_is_rejected_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _, _) = dialogue_project(dir.path());
    let mut cfg = VolcTtsConfig {
        endpoint: "not-a-url".into(),
        cluster: "volcano_tts".into(),
        app_id_secret_name: "volc.appid".into(),
        token_secret_name: "volc.access_token".into(),
        concurrency: 0,
        timeout_ms: 0,
        speed_ratio: 1.0,
    };
    let cloud = CloudRenderOptions {
        volc: Some(cfg.clone()),
        local_only: false,
        price_micro_yuan_per_10k_chars: 0,
    };
    let r = Renderer::start_with_cloud(
        project.clone(),
        Arc::new(FakeTts::default()),
        Arc::new(Events::default()),
        config(),
        cloud,
        secrets(),
    );
    assert!(r.is_err());
    cfg.endpoint = String::new();
    assert!(volc_tts_engine(cfg, secrets()).is_err());
}

#[test]
fn volc_preview_engine_synthesizes() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![success_reply()]));
    let engine = volc_tts_engine(volc_config(&server), secrets()).unwrap();
    let audio = rt
        .block_on(engine.synthesize(TtsRequest {
            text: "你好。".into(),
            voice_id: VOLC.into(),
            language: "chinese".into(),
            seed: 1,
            instruct: None,
        }))
        .unwrap();
    assert_eq!(audio.sample_rate, 24_000);
    assert_eq!(audio.sample_count(), 480);
    let e = rt
        .block_on(engine.synthesize(TtsRequest {
            text: "你好。".into(),
            voice_id: "qwen3:vivian".into(),
            language: "chinese".into(),
            seed: 1,
            instruct: None,
        }))
        .unwrap_err();
    assert!(matches!(e, EngineError::Failed { .. }), "{e:?}");
}

/// 设计 §11-8：声音目录带情绪支持标记，界面据此置灰情绪控件。
#[test]
fn voice_catalog_reports_emotion_support() {
    let all = aw_ffi::voice_catalog();
    assert!(all.iter().any(|v| v.supports_emotion));
    assert!(all.iter().any(|v| !v.supports_emotion));
    assert!(aw_ffi::voice_supports_emotion("qwen3:vivian".into()));
    assert!(aw_ffi::voice_supports_emotion(
        "volc:BV700_streaming".into()
    ));
    assert!(!aw_ffi::voice_supports_emotion(
        "volc:BV001_streaming".into()
    ));
    assert!(!aw_ffi::voice_supports_emotion("other:x".into()));
}

/// 确认切换期间扣住的云端句不发请求；放开后照常合成。
#[test]
fn held_cloud_line_sends_nothing_until_released() {
    let dir = tempfile::tempdir().unwrap();
    let (project, ch, line, he) = dialogue_project(dir.path());
    project.set_character_voice(he, Some(VOLC.into())).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(FakeServer::start(vec![success_reply()]));
    let (engine, events) = (Arc::new(FakeTts::default()), Arc::new(Events::default()));
    let cloud = CloudRenderOptions {
        volc: Some(volc_config(&server)),
        local_only: false,
        price_micro_yuan_per_10k_chars: 10_000,
    };
    let paused = aw_ffi::RendererConfig {
        start_paused: true,
        held_cloud: vec![line],
        ..config()
    };
    let r = Renderer::start_with_cloud(
        project.clone(),
        engine.clone(),
        events.clone(),
        paused,
        cloud,
        secrets(),
    )
    .unwrap();
    r.enqueue_chapter(ch).unwrap();
    r.resume();
    events.wait("本机做完", |e| e.contains(&CoreEvent::Idle));
    assert!(!engine.requests.lock().unwrap().is_empty());
    assert_eq!(project.cloud_spend().unwrap().spent_micro_yuan, 0);
    r.hold_cloud(vec![]);
    events.wait("章就绪", |e| {
        e.contains(&CoreEvent::ChapterReady { chapter_id: ch })
    });
    rt.block_on(r.shutdown());
    assert!(project.cloud_spend().unwrap().spent_micro_yuan > 0);
}
