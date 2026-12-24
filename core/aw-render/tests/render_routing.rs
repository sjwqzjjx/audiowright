// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 多引擎路由（设计 §4）：按声音前缀分给本机 / 火山引擎，各自并发上限；情绪指令只给台词；
//! 只用本机、没配云端时整体暂停一次并给中文原因；取消对云端句同样生效。

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use aw_project::{AgeGroup, Emotion, Gender, NarrationMode, Project, SegmentKind, SegmentStatus};
use aw_render::{CloudOptions, RenderEvent, Renderer, Synth, emotion_instruct};
use aw_text::Lang;
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";

struct Setup<'a> {
    local: &'a Arc<FakeEngine>,
    cloud: Option<&'a Arc<FakeEngine>>,
    local_lanes: u32,
    cloud_lanes: u32,
    local_only: bool,
}

fn start_routed(path: &std::path::Path, s: Setup<'_>, rec: &Arc<Recorder>) -> Renderer {
    let cloud = CloudOptions {
        engine: s.cloud.map(|c| c.clone() as Arc<dyn Synth>),
        concurrency: s.cloud_lanes,
        local_only: s.local_only,
        price_micro_per_10k_chars: 0,
        ..Default::default()
    };
    Renderer::start_with_cloud(
        path,
        s.local.clone(),
        cloud,
        rec.clone(),
        common::config(s.local_lanes),
    )
    .unwrap()
}

fn setup<'a>(local: &'a Arc<FakeEngine>, cloud: Option<&'a Arc<FakeEngine>>) -> Setup<'a> {
    Setup {
        local,
        cloud,
        local_lanes: 2,
        cloud_lanes: 4,
        local_only: false,
    }
}

/// 把一章里第奇数句改成火山声音，返回 (本机句文本, 云端句文本)。
fn split_voices(path: &std::path::Path, ch: i64) -> (Vec<String>, Vec<String>) {
    let p = Project::open(path).unwrap();
    let (mut local, mut cloud) = (Vec::new(), Vec::new());
    for (i, s) in p.segments(ch, 0, 1000).unwrap().iter().enumerate() {
        if i % 2 == 1 {
            p.set_segment_voice_override(s.id, Some(VOLC)).unwrap();
            cloud.push(s.text_spoken.clone());
        } else {
            local.push(s.text_spoken.clone());
        }
    }
    (local, cloud)
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + common::WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "等待超时：{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn routes_by_voice_prefix_with_separate_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 15);
    let ch = common::chapter_ids(&path)[0];
    let (local_texts, cloud_texts) = split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(60));
    let cloud = Arc::new(FakeEngine::new(60));
    let rec = Arc::new(Recorder::default());
    let s = Setup {
        cloud_lanes: 3,
        ..setup(&local, Some(&cloud))
    };
    let r = start_routed(&path, s, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);

    assert_eq!(sorted(local.texts()), sorted(local_texts));
    assert_eq!(sorted(cloud.texts()), sorted(cloud_texts.clone()));
    assert!(
        cloud
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|q| q.voice_id == VOLC)
    );
    let lp = local.peak.load(Ordering::SeqCst);
    let cp = cloud.peak.load(Ordering::SeqCst);
    assert_eq!((lp, cp), (2, 3), "各自用满自己的并发且不超限");
    assert!(common::all_ready(&path, ch));
    // 云端句记录云端档位：换本机档位时只重做本机句
    let p = Project::open(&path).unwrap();
    let total = common::segments(&path, ch).len();
    assert_eq!(
        p.mark_stale_unless_profile("other-profile").unwrap() as usize,
        total - cloud_texts.len()
    );
}

#[test]
fn instruct_only_for_character_dialogue() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project_from(
        dir.path(),
        "第1章 标题\n\u{3000}\u{3000}他说：“你给我出去！”\n\u{3000}\u{3000}她说：“好的。”\n",
    );
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let segs = p.segments(ch, 0, 100).unwrap();
    let dialogue: Vec<_> = segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect();
    assert_eq!(dialogue.len(), 2);
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    let he = p
        .add_character("张三", Gender::Male, AgeGroup::Adult)
        .unwrap();
    p.set_segment_speaker(dialogue[0].id, he).unwrap();
    p.set_segment_emotion(dialogue[0].id, Emotion::Angry, 0.9)
        .unwrap();
    p.set_character_voice(he, Some(VOLC)).unwrap();
    // 第二句情绪写了但仍归旁白：不带情绪
    p.set_segment_emotion(dialogue[1].id, Emotion::Sad, 0.9)
        .unwrap();
    drop(p);

    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start_routed(&path, setup(&local, Some(&cloud)), &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);

    let creqs = cloud.requests.lock().unwrap().clone();
    assert_eq!(creqs.len(), 1);
    assert_eq!(creqs[0].emotion, Some(Emotion::Angry));
    assert!((creqs[0].intensity - 0.9).abs() < 1e-6);
    assert_eq!(
        creqs[0].instruct.as_deref(),
        emotion_instruct(Emotion::Angry, 0.9, Lang::Zh)
    );
    let lreqs = local.requests.lock().unwrap().clone();
    assert!(!lreqs.is_empty());
    assert!(
        lreqs
            .iter()
            .all(|q| q.instruct.is_none() && q.emotion.is_none())
    );
}

#[test]
fn local_instruct_reaches_engine_and_tier_change_rerenders() {
    let dir = tempfile::tempdir().unwrap();
    let path =
        common::make_project_from(dir.path(), "第1章 标题\n\u{3000}\u{3000}他说：“出去！”\n");
    let ch = common::chapter_ids(&path)[0];
    let p = Project::open(&path).unwrap();
    let d = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Dialogue)
        .unwrap();
    p.set_narration_mode(NarrationMode::Multi).unwrap();
    let he = p
        .add_character("张三", Gender::Male, AgeGroup::Adult)
        .unwrap();
    p.set_segment_speaker(d.id, he).unwrap();
    p.set_segment_emotion(d.id, Emotion::Angry, 0.5).unwrap();
    let local = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start_routed(&path, setup(&local, None), &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let with_instruct: Vec<_> = local
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter_map(|q| q.instruct.clone())
        .collect();
    assert_eq!(
        with_instruct,
        vec![
            emotion_instruct(Emotion::Angry, 0.5, Lang::Zh)
                .unwrap()
                .to_string()
        ]
    );

    // 同档内调强度：不过时
    p.set_segment_emotion(d.id, Emotion::Angry, 0.65).unwrap();
    assert_eq!(p.segment(d.id).unwrap().status, SegmentStatus::Ready);
    // 跨档：过时，重做时带“非常”的指令
    p.set_segment_emotion(d.id, Emotion::Angry, 0.95).unwrap();
    assert_eq!(p.segment(d.id).unwrap().status, SegmentStatus::Stale);
    let calls = local.calls();
    rec.clear();
    let r = start_routed(&path, setup(&local, None), &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(local.calls(), calls + 1);
    let last = local.requests.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        last.instruct.as_deref(),
        emotion_instruct(Emotion::Angry, 0.95, Lang::Zh)
    );
}

fn failed_messages(rec: &Recorder) -> Vec<String> {
    rec.events()
        .into_iter()
        .filter_map(|e| match e {
            RenderEvent::SegmentFailed {
                message,
                will_retry: false,
                ..
            } => Some(message),
            _ => None,
        })
        .collect()
}

fn blocked_events(rec: &Recorder) -> Vec<(u32, String)> {
    rec.events()
        .into_iter()
        .filter_map(|e| match e {
            RenderEvent::CloudVoiceBlocked { segments, message } => Some((segments, message)),
            _ => None,
        })
        .collect()
}

fn wait_blocked(rec: &Recorder) {
    rec.wait("云端声音被拦下", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::CloudVoiceBlocked { .. }))
    });
}

#[test]
fn cloud_voice_without_engine_pauses_once_with_reason() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    let (_, cloud_texts) = split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start_routed(&path, setup(&local, None), &rec);
    r.enqueue_chapter(ch).unwrap();
    wait_blocked(&rec);
    std::thread::sleep(Duration::from_millis(100));
    let blocked = blocked_events(&rec);
    assert_eq!(blocked.len(), 1, "只暂停、通知一次：{blocked:?}");
    let (n, msg) = &blocked[0];
    assert_eq!(*n as usize, cloud_texts.len());
    assert!(
        msg.contains("未配置火山引擎") && msg.contains(&n.to_string()) && msg.contains("暂停"),
        "{msg}"
    );
    assert!(failed_messages(&rec).is_empty(), "不逐句标失败");
    assert!(local.texts().iter().all(|t| !cloud_texts.contains(t)));
    let segs = common::segments(&path, ch);
    assert!(
        segs.iter()
            .filter(|s| cloud_texts.contains(&s.text_spoken))
            .all(|s| matches!(s.status, SegmentStatus::Pending | SegmentStatus::Stale)),
        "云端句留在待合成"
    );
    // 换成本机声音后继续，整章做完
    let p = Project::open(&path).unwrap();
    for s in &segs {
        p.set_segment_voice_override(s.id, None).unwrap();
    }
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert!(common::all_ready(&path, ch));
}

#[test]
fn local_only_pauses_once_instead_of_failing() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let s = Setup {
        local_only: true,
        ..setup(&local, Some(&cloud))
    };
    let r = start_routed(&path, s, &rec);
    r.enqueue_chapter(ch).unwrap();
    wait_blocked(&rec);
    std::thread::sleep(Duration::from_millis(100));
    common::shutdown(r);
    assert_eq!(cloud.calls(), 0);
    assert!(failed_messages(&rec).is_empty());
    let blocked = blocked_events(&rec);
    assert_eq!(blocked.len(), 1);
    assert!(blocked[0].1.contains("只用本机"), "{}", blocked[0].1);
}

/// 云端通道占满、本机空闲时点“换一版”云端句：留在队列里，云端空出来后照样重做。
#[test]
fn regen_while_cloud_busy_is_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let p = Project::open(&path).unwrap();
    for c in &ch {
        for s in p.segments(*c, 0, 100).unwrap() {
            p.set_segment_voice_override(s.id, Some(VOLC)).unwrap();
        }
    }
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let s = Setup {
        cloud_lanes: 1,
        ..setup(&local, Some(&cloud))
    };
    let r = start_routed(&path, s, &rec);
    r.enqueue_chapter(ch[0]).unwrap();
    rec.wait_chapter(ch[0]);
    let seg = common::segments(&path, ch[0])[1].id;
    let held = common::segments(&path, ch[1])[0].clone();
    cloud.hold(&held.text_spoken);
    rec.clear();
    r.enqueue_chapter(ch[1]).unwrap();
    rec.wait("开始卡住句", |e| {
        e.iter().any(|x| {
            matches!(x, RenderEvent::SegmentStarted { segment_id, .. } if *segment_id == held.id)
        })
    });
    r.regenerate(seg).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    cloud.release();
    rec.wait_chapter(ch[1]);
    std::thread::sleep(Duration::from_millis(300));
    common::shutdown(r);
    let st = common::segments(&path, ch[0])[1].status;
    assert_eq!(st, SegmentStatus::Ready, "换一版的云端句被丢下：{st:?}");
}

#[test]
fn cancel_aborts_cloud_requests() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let ch = common::chapter_ids(&path)[0];
    let (_, cloud_texts) = split_voices(&path, ch);
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&cloud_texts[0]);
    let rec = Arc::new(Recorder::default());
    let r = start_routed(&path, setup(&local, Some(&cloud)), &rec);
    r.enqueue_chapter(ch).unwrap();
    wait_until("云端请求发出", || {
        cloud.texts().contains(&cloud_texts[0]) && cloud.in_flight.load(Ordering::SeqCst) > 0
    });
    r.cancel_all();
    wait_until("取消后云端请求结束", || {
        cloud.in_flight.load(Ordering::SeqCst) == 0
    });
    common::shutdown(r);
    let held = common::segments(&path, ch)
        .into_iter()
        .find(|s| s.text_spoken == cloud_texts[0])
        .unwrap();
    assert_eq!(held.status, SegmentStatus::Pending);
}

#[test]
fn local_busy_does_not_finish_chapter_early() {
    // 本机通道被另一章的长句占满时，排队章里等本机的句子不能被当成“没有可做的”而把任务置 Done
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let first = common::segments(&path, ch[0]);
    let local = Arc::new(FakeEngine::new(1));
    local.hold(&first[1].text_spoken);
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let s = Setup {
        local_lanes: 1,
        ..setup(&local, Some(&cloud))
    };
    let r = start_routed(&path, s, &rec);
    r.enqueue_chapter(ch[0]).unwrap();
    r.enqueue_chapter(ch[1]).unwrap();
    wait_until("长句开始合成", || {
        local.texts().contains(&first[1].text_spoken)
    });
    std::thread::sleep(Duration::from_millis(100));
    local.release();
    rec.wait_chapter(ch[1]);
    common::shutdown(r);
    assert!(common::all_ready(&path, ch[1]));
}
