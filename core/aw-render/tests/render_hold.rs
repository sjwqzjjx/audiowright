// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 确认切换期间扣住受影响的云端句：不再派发、不计费；本机句照常；不碰暂停状态。

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aw_project::Project;
use aw_render::{CloudOptions, RenderEvent, Renderer, RendererConfig, Synth};
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";

/// 前 `cloud` 句用云端，其余本机。返回全部句子 id。
fn book(path: &Path, cloud: usize) -> (i64, Vec<i64>) {
    let ch = common::chapter_ids(path)[0];
    let p = Project::open(path).unwrap();
    let ids: Vec<i64> = common::segments(path, ch).iter().map(|s| s.id).collect();
    for &id in &ids[..cloud] {
        p.set_segment_voice_override(id, Some(VOLC)).unwrap();
    }
    (ch, ids)
}

struct Rig {
    r: Renderer,
    local: Arc<FakeEngine>,
    cloud: Arc<FakeEngine>,
    rec: Arc<Recorder>,
}

fn start(path: &Path, held: &[i64], paused: bool) -> Rig {
    let (local, cloud) = (Arc::new(FakeEngine::new(1)), Arc::new(FakeEngine::new(1)));
    let rec = Arc::new(Recorder::default());
    let options = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        price_micro_per_10k_chars: 10_000,
        ..Default::default()
    };
    let config = RendererConfig {
        held_cloud: held.to_vec(),
        start_paused: paused,
        ..common::config(1)
    };
    let r = Renderer::start_with_cloud(path, local.clone(), options, rec.clone(), config).unwrap();
    Rig {
        r,
        local,
        cloud,
        rec,
    }
}

fn spent(path: &Path) -> u64 {
    let p = Project::open(path).unwrap();
    p.cloud_spend().unwrap().spent_micro
}

/// 扣住的云端句占满取句窗口（还超过一页）时，后面的本机句和没扣住的云端句照常做完。
#[test]
fn held_cloud_lines_wait_while_everything_else_continues() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 200);
    let (ch, ids) = book(&path, 160);
    let (held, free) = ids.split_at(150);
    let rig = start(&path, held, true);
    rig.r.enqueue_chapter(ch).unwrap();
    rig.r.resume();
    rig.rec.wait("空闲", |e| e.contains(&RenderEvent::Idle));
    assert_eq!(rig.cloud.calls() as usize, 10, "扣住的句子被派发了");
    assert_eq!(rig.local.calls() as usize, free.len() - 10);
    let jobs = Project::open(&path).unwrap().queued_job_chapters().unwrap();
    assert_eq!(jobs, [ch], "章还没做完，不能从队列里去掉");

    rig.r.hold_cloud(vec![]);
    rig.rec.wait_chapter(ch);
    common::shutdown(rig.r);
    assert_eq!(rig.cloud.calls(), 160);
    assert!(common::all_ready(&path, ch));
}

/// 运行中扣住：已发出的做完并计费，之后不再发；试听、换一版同样等着，放开后补上。
#[test]
fn holding_midway_stops_new_charges_even_for_urgent_requests() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 6);
    let (ch, ids) = book(&path, 7);
    let rig = start(&path, &[], true);
    rig.r.hold_cloud(ids.clone());
    rig.r.resume();
    rig.r.enqueue_chapter(ch).unwrap();
    rig.r.enqueue_preview(vec![ids[2]]);
    rig.r.regenerate(ids[3]).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!((rig.cloud.calls(), spent(&path)), (0, 0));

    rig.r.hold_cloud(vec![]);
    rig.rec.wait_chapter(ch);
    common::shutdown(rig.r);
    assert_eq!(rig.cloud.calls() as usize, ids.len());
}

#[test]
fn releasing_the_hold_never_resumes_a_paused_renderer() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 4);
    let (ch, ids) = book(&path, 3);
    let rig = start(&path, &ids, true);
    rig.r.enqueue_chapter(ch).unwrap();
    rig.r.hold_cloud(vec![]);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        rig.cloud.calls() + rig.local.calls(),
        0,
        "用户的暂停被解除了"
    );
    rig.r.resume();
    rig.rec.wait_chapter(ch);
    common::shutdown(rig.r);
}

/// 换声音的清单里有现在还是本机声音的句子：扣住只管云端，本机句照常合成。
#[test]
fn holding_a_local_line_does_not_stop_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 6);
    let (ch, ids) = book(&path, 2);
    let rig = start(&path, &ids, true);
    rig.r.enqueue_chapter(ch).unwrap();
    rig.r.resume();
    rig.rec.wait("空闲", |e| e.contains(&RenderEvent::Idle));
    assert_eq!(rig.local.calls() as usize, ids.len() - 2);
    assert_eq!(rig.cloud.calls(), 0);
    common::shutdown(rig.r);
}

/// 放开后没有可做的句子也要再报一次空闲，界面才不会停在“合成中”。
#[test]
fn releasing_with_nothing_left_reports_idle_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let (ch, ids) = book(&path, 0);
    let rig = start(&path, &ids, false);
    rig.r.enqueue_chapter(ch).unwrap();
    rig.rec.wait_chapter(ch);
    rig.rec
        .wait("空闲", |e| e.last() == Some(&RenderEvent::Idle));
    std::thread::sleep(Duration::from_millis(100));
    rig.rec.clear();
    rig.r.hold_cloud(vec![]);
    rig.rec.wait("再次空闲", |e| e.contains(&RenderEvent::Idle));
    common::shutdown(rig.r);
}
