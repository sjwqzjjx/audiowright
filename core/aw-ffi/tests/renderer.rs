// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI 渲染器：假 TtsEngine 渲染一章，核对事件、缓存路径、进度查询和队列。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aw_ffi::{
    CoreEvent, CoreEventListener, EngineError, JobState, Project, Renderer, RendererConfig,
    RendererError, SegmentStatus, TtsAudio, TtsEngine, TtsRequest,
};

#[derive(Default)]
struct FakeTts {
    calls: AtomicU32,
    languages: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl TtsEngine for FakeTts {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.languages.lock().unwrap().push(req.language.clone());
        if req.text.contains("不可用") {
            return Err(EngineError::Unavailable {
                message: "没有模型".into(),
            });
        }
        Ok(TtsAudio::from_samples(24_000, "fake-small", &[0.1; 2400]))
    }
}

#[derive(Default)]
struct Events {
    list: Mutex<Vec<CoreEvent>>,
    cv: Condvar,
}

impl CoreEventListener for Events {
    fn on_event(&self, event: CoreEvent) {
        self.list.lock().unwrap().push(event);
        self.cv.notify_all();
    }
}

impl Events {
    fn wait(&self, pred: impl Fn(&[CoreEvent]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut list = self.list.lock().unwrap();
        while !pred(&list) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "等待超时：{:?}", *list);
            list = self.cv.wait_timeout(list, left).unwrap().0;
        }
    }
}

fn make_project(dir: &std::path::Path, text: &str) -> String {
    let src = dir.join("书.txt");
    std::fs::write(&src, text).unwrap();
    let book = aw_import::open_source(&src).unwrap();
    let dest = dir.join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Volumes,
        language: None,
    };
    aw_project::create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    dest.to_string_lossy().into_owned()
}

fn config() -> RendererConfig {
    RendererConfig {
        concurrency: 2,
        voice_id_default: "qwen3:Vivian".into(),
        lookahead: 8,
        model_profile: "fake-small".into(),
        clone_model_profile: None,
        held_cloud: Vec::new(),
        start_paused: false,
        cloud_paused: false,
    }
}

#[test]
fn renders_chapter_through_ffi() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_project(
        dir.path(),
        "第一卷\n第一章 开始\n\u{3000}\u{3000}甲。\n\u{3000}\u{3000}乙。\n第二章 继续\n\u{3000}\u{3000}丙。\n",
    );
    let project = Project::open(path).unwrap();
    let chapters = project.chapters().unwrap();
    let ch = chapters[0].id;
    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let r = Renderer::start(project.clone(), engine.clone(), events.clone(), config()).unwrap();
    assert_eq!(r.enqueue_chapter(ch).unwrap(), 1);
    events.wait(|e| e.contains(&CoreEvent::ChapterReady { chapter_id: ch }));
    events.wait(|e| e.last() == Some(&CoreEvent::Idle));
    futures::executor::block_on(r.shutdown());

    assert_eq!(engine.calls.load(Ordering::SeqCst), 3);
    assert!(
        engine
            .languages
            .lock()
            .unwrap()
            .iter()
            .all(|l| l == "chinese")
    );
    let list = events.list.lock().unwrap().clone();
    assert_eq!(
        list.iter()
            .filter(|e| matches!(e, CoreEvent::SegmentStarted { .. }))
            .count(),
        3
    );
    assert!(list.iter().any(|e| matches!(
        e,
        CoreEvent::SegmentReady { chapter_id, cached: false, duration_ms: 100, .. } if *chapter_id == ch
    )));
    assert!(list.iter().any(|e| matches!(e, CoreEvent::Progress { .. })));

    for s in project.segments(ch, 0, 100).unwrap() {
        assert_eq!(s.status, SegmentStatus::Ready);
        let file = project.segment_audio_path(s.id).unwrap().expect("缓存文件");
        assert!(std::path::Path::new(&file).is_file());
        let m = project.render_manifest(s.id).unwrap().unwrap();
        assert_eq!(m.model_id, "fake-small");
        assert_eq!(m.voice_id, "qwen3:Vivian");
        assert_eq!(m.voice_revision, 1);
        assert_eq!(m.reference_fingerprint, None);
        assert!(!m.degraded);
    }
    assert_eq!(project.degraded_count("fake-small".into()).unwrap(), 0);
    assert_eq!(project.mark_degraded_stale("fake-small".into()).unwrap(), 0);
    let status = project.chapter_render_status(ch).unwrap();
    assert_eq!(
        (status.total, status.ready, status.failed, status.rendering),
        (3, 3, 0, 0)
    );
    assert_eq!(status.est_remaining_ms, 0);
    let vol = project.volumes().unwrap()[0].id;
    assert_eq!(project.volume_render_status(vol).unwrap().ready, 3);
    assert_eq!(project.book_render_status().unwrap().total, 5);
    let queue = project.queue().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].chapter_id, ch);
    assert_eq!(queue[0].state, JobState::Done);
    assert_eq!(queue[0].volume_title.as_deref(), Some("第一卷"));
    assert_eq!((queue[0].ready, queue[0].total), (3, 3));
    assert_eq!(
        project
            .mark_stale_unless_profile("fake-small".into())
            .unwrap(),
        0
    );
    assert_eq!(
        project
            .mark_stale_unless_profile("fake-large".into())
            .unwrap(),
        3
    );
}

#[test]
fn unavailable_and_gc_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_project(dir.path(), "第一章 开始\n\u{3000}\u{3000}现在不可用。\n");
    let project = Project::open(path).unwrap();
    let ch = project.chapters().unwrap()[0].id;
    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let r = Renderer::start(project.clone(), engine, events.clone(), config()).unwrap();
    r.enqueue_book().unwrap();
    events.wait(|e| {
        e.iter()
            .any(|x| matches!(x, CoreEvent::EngineUnavailable { message } if message.contains("没有模型")))
    });
    assert!(matches!(
        r.regenerate(-1),
        Err(RendererError::Project { .. })
    ));
    let stats = r.gc_cache().unwrap();
    assert_eq!(stats.removed_files, 0);
    // 同一项目第二个渲染器被拒绝
    let second = Renderer::start(
        project.clone(),
        Arc::new(FakeTts::default()),
        events.clone(),
        config(),
    );
    assert!(matches!(second, Err(aw_ffi::ProjectError::Busy { .. })));
    futures::executor::block_on(r.shutdown());
    // shutdown 返回后锁已释放
    let again = Renderer::start(
        project.clone(),
        Arc::new(FakeTts::default()),
        events,
        config(),
    )
    .unwrap();
    futures::executor::block_on(again.shutdown());
    // 停止后调用返回 Stopped
    assert!(matches!(
        r.enqueue_chapter(ch),
        Err(RendererError::Stopped { .. })
    ));
}

/// 带暂停启动：排队后也不合成；只恢复本机后照常渲染；内部重启式停止没有云端时不等待。
#[test]
fn start_paused_then_resume_local_through_ffi() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_project(dir.path(), "第一章 开始\n\u{3000}\u{3000}甲。\n");
    let project = Project::open(path).unwrap();
    let ch = project.chapters().unwrap()[0].id;
    let engine = Arc::new(FakeTts::default());
    let events = Arc::new(Events::default());
    let paused = RendererConfig {
        start_paused: true,
        cloud_paused: true,
        ..config()
    };
    let r = Renderer::start(project.clone(), engine.clone(), events.clone(), paused).unwrap();
    assert_eq!(r.enqueue_chapter(ch).unwrap(), 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0, "带暂停启动不应合成");
    r.resume_local();
    events.wait(|e| e.contains(&CoreEvent::ChapterReady { chapter_id: ch }));
    let abandoned = futures::executor::block_on(r.shutdown_settling_cloud(5_000));
    assert_eq!(abandoned, 0);
    // 停下后项目锁已释放，可以立即重新启动
    let again = Renderer::start(project, engine, events, config()).unwrap();
    futures::executor::block_on(again.shutdown());
}
