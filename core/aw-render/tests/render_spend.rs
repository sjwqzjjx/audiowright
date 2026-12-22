// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端花费（设计 §6）：成功一句记一次账；超过本书上限暂停并给中文原因；提高上限后继续；
//! 缓存命中不计费。

mod common;

use std::sync::Arc;

use aw_project::Project;
use aw_render::{
    CloudOptions, RenderEvent, Renderer, Synth, billable_chars, cloud_cost_micro, format_yuan,
};
use common::{FakeEngine, Recorder};

const VOLC: &str = "volc:BV001_streaming";
/// 1 微元 / 字。
const PRICE: u64 = 10_000;

fn start(
    path: &std::path::Path,
    local: &Arc<FakeEngine>,
    cloud: &Arc<FakeEngine>,
    rec: &Arc<Recorder>,
) -> Renderer {
    let opts = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        concurrency: 4,
        local_only: false,
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    Renderer::start_with_cloud(path, local.clone(), opts, rec.clone(), common::config(2)).unwrap()
}

/// 整章改用火山声音，返回每句的计费字数。
fn all_cloud(path: &std::path::Path, ch: i64) -> Vec<u64> {
    let p = Project::open(path).unwrap();
    p.segments(ch, 0, 1000)
        .unwrap()
        .iter()
        .map(|s| {
            p.set_segment_voice_override(s.id, Some(VOLC)).unwrap();
            billable_chars(&s.text_spoken)
        })
        .collect()
}

#[test]
fn cost_rounds_up_per_sentence() {
    assert_eq!(cloud_cost_micro(7, 10_000), 7);
    assert_eq!(cloud_cost_micro(1, 5_000_000), 500);
    assert_eq!(cloud_cost_micro(3, 1), 1);
    assert_eq!(cloud_cost_micro(0, 5_000_000), 0);
    assert_eq!(cloud_cost_micro(10, 0), 0);
    assert_eq!(billable_chars("你好，World"), 8);
    assert_eq!(format_yuan(1_234_567), "¥1.23");
    assert_eq!(format_yuan(0), "¥0.00");
}

#[test]
fn spending_is_recorded_and_cache_hits_are_free() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let chars = all_cloud(&path, ch);
    let total: u64 = chars.iter().sum();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, total);

    // 状态丢了、缓存还在：重渲染不调用云端、不计费
    rusqlite::Connection::open(path.join("project.sqlite"))
        .unwrap()
        .execute("UPDATE segment SET status = 'Stale'", [])
        .unwrap();
    let calls = cloud.calls();
    rec.clear();
    let r = start(&path, &local, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), calls);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, total);
}

#[test]
fn limit_pauses_rendering_until_raised() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let chars = all_cloud(&path, ch);
    let total: u64 = chars.iter().sum();
    // 上限只够前两句
    let limit = chars[0] + chars[1];
    Project::open(&path)
        .unwrap()
        .set_cloud_spend_limit(Some(limit))
        .unwrap();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec);
    r.enqueue_chapter(ch).unwrap();
    rec.wait("花费上限", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::CloudSpendLimitReached { .. }))
    });
    // 等在飞的做完
    rec.wait("两句就绪", |e| {
        e.iter()
            .filter(|e| matches!(e, RenderEvent::SegmentReady { .. }))
            .count()
            == 2
    });
    let msg = rec
        .events()
        .into_iter()
        .find_map(|e| match e {
            RenderEvent::CloudSpendLimitReached {
                spent_micro,
                limit_micro,
                message,
            } => Some((spent_micro, limit_micro, message)),
            _ => None,
        })
        .unwrap();
    assert_eq!(msg.1, limit);
    assert!(
        msg.2.contains("上限") && msg.2.contains("暂停"),
        "{}",
        msg.2
    );
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(cloud.calls(), 2, "超限后不再提交云端请求");
    assert_eq!(
        rec.count(|e| matches!(e, RenderEvent::CloudSpendLimitReached { .. })),
        1,
        "只通知一次"
    );
    let p = Project::open(&path).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, limit);

    // 提高上限、继续
    p.set_cloud_spend_limit(Some(total)).unwrap();
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), chars.len() as u32);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, total);
}

/// 记账写库失败：句子照样就绪、音频留在缓存，渲染暂停；恢复后补记，花费一分不少。
#[test]
fn charge_failure_keeps_audio_and_bills_later() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    let chars = all_cloud(&path, ch);
    let total: u64 = chars.iter().sum();
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_spend BEFORE UPDATE OF cloud_spent_micro ON book
         BEGIN SELECT RAISE(ABORT, 'spend write refused'); END;",
    )
    .unwrap();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let opts = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        concurrency: 1,
        local_only: false,
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    let r = Renderer::start_with_cloud(&path, local.clone(), opts, rec.clone(), common::config(1))
        .unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("记账失败暂停", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::EngineUnavailable { .. }))
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    let segs = common::segments(&path, ch);
    let ready = segs
        .iter()
        .filter(|s| s.status == aw_project::SegmentStatus::Ready)
        .count();
    assert_eq!(ready, 1, "合成好的那句照样就绪：{segs:?}");
    assert!(
        segs.iter()
            .all(|s| s.status != aw_project::SegmentStatus::Rendering),
        "不能卡在合成中"
    );
    db.execute_batch("DROP TRIGGER no_spend;").unwrap();
    r.resume();
    rec.wait_chapter(ch);
    common::shutdown(r);
    assert_eq!(cloud.calls(), chars.len() as u32);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, total, "补记后不少记");
}

/// 渲染中途在界面上下调上限：下一句云端句提交前就生效，不必先 resume。
#[test]
fn lowered_limit_applies_without_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 3);
    let ch = common::chapter_ids(&path)[0];
    all_cloud(&path, ch);
    let first = common::segments(&path, ch)[0].text_spoken.clone();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    cloud.hold(&first);
    let rec = Arc::new(Recorder::default());
    let opts = CloudOptions {
        engine: Some(cloud.clone() as Arc<dyn Synth>),
        concurrency: 1,
        local_only: false,
        price_micro_per_10k_chars: PRICE,
        ..Default::default()
    };
    let r = Renderer::start_with_cloud(&path, local.clone(), opts, rec.clone(), common::config(1))
        .unwrap();
    r.enqueue_chapter(ch).unwrap();
    rec.wait("第一句开始", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::SegmentStarted { .. }))
    });
    let p = Project::open(&path).unwrap();
    p.set_cloud_spend_limit(Some(1)).unwrap();
    cloud.release();
    rec.wait("花费上限", |e| {
        e.iter()
            .any(|e| matches!(e, RenderEvent::CloudSpendLimitReached { .. }))
    });
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1, "下调上限后不再提交");
}

#[test]
fn estimate_counts_unready_cloud_segments_only() {
    use aw_render::{EstimateOptions, estimate_cloud_cost};
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 2, 3);
    let ch = common::chapter_ids(&path);
    let chars = all_cloud(&path, ch[0]);
    let p = Project::open(&path).unwrap();
    let opts = EstimateOptions {
        voice_id_default: common::VOICE.into(),
        price_micro_per_10k_chars: 5_000_000,
    };
    let e = estimate_cloud_cost(&p, &opts).unwrap();
    let total: u64 = chars.iter().sum();
    assert_eq!(e.segments, chars.len() as u32);
    assert_eq!(e.chars, total);
    assert_eq!(e.cost_micro, cloud_cost_micro(total, 5_000_000));
    // 书默认声音换成火山：第二章也算进来
    p.set_default_voice_id(Some(VOLC)).unwrap();
    let e2 = estimate_cloud_cost(&p, &opts).unwrap();
    assert_eq!(e2.segments, 8);
    // 渲染完的不算
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec);
    r.enqueue_chapter(ch[0]).unwrap();
    rec.wait_chapter(ch[0]);
    common::shutdown(r);
    let e3 = estimate_cloud_cost(&p, &opts).unwrap();
    assert_eq!(e3.segments, 4);
}

#[test]
fn reservation_failure_never_reaches_the_engine_and_preview_can_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let id = common::segments(&path, ch)[1].id;
    let p = Project::open(&path).unwrap();
    p.set_segment_voice_override(id, Some(VOLC)).unwrap();
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_charge BEFORE INSERT ON cloud_charge
        BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .unwrap();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let r = start(&path, &local, &cloud, &rec);
    r.enqueue_preview(vec![id]);
    rec.wait("不能预留则暂停", |es| {
        es.iter()
            .any(|e| matches!(e, RenderEvent::EngineUnavailable { .. }))
    });
    assert_eq!(cloud.calls(), 0);
    assert_eq!(r.cloud_metrics().unwrap().reserved_micro, 0);
    assert_eq!(
        p.candidate(id).unwrap().status,
        aw_project::SegmentStatus::Pending
    );
    db.execute_batch("DROP TRIGGER refuse_charge;").unwrap();
    r.resume();
    rec.wait("恢复试听", |es| {
        es.iter()
            .any(|e| matches!(e, RenderEvent::SegmentReady { .. }))
    });
    common::shutdown(r);
    assert_eq!(cloud.calls(), 1);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
}

#[test]
fn billed_cache_failure_still_blocks_after_restart_without_double_counting() {
    let dir = tempfile::tempdir().unwrap();
    let path = common::make_project(dir.path(), 1, 1);
    let ch = common::chapter_ids(&path)[0];
    let id = common::segments(&path, ch)[1].id;
    let p = Project::open(&path).unwrap();
    p.set_segment_voice_override(id, Some(VOLC)).unwrap();
    let local = Arc::new(FakeEngine::new(1));
    let cloud = Arc::new(FakeEngine::new(1));
    let rec = Arc::new(Recorder::default());
    let cache = path.join(aw_project::AUDIO_CACHE_DIR);
    if cache.is_dir() {
        std::fs::rename(&cache, path.join("empty-cache")).unwrap();
    }
    std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::fs::write(&cache, "占用目录位置").unwrap();
    for _ in 0..2 {
        rec.clear();
        let r = start(&path, &local, &cloud, &rec);
        r.enqueue_chapter(ch).unwrap();
        rec.wait("音频未保存", |es| {
            es.iter().any(|e| {
                matches!(e,
            RenderEvent::SegmentFailed {segment_id, will_retry: false, ..} if *segment_id == id)
            })
        });
        assert_eq!(r.cloud_metrics().unwrap().unknown_micro, 0);
        common::shutdown(r);
        if cache.is_file() {
            std::fs::rename(&cache, path.join("obstruction")).unwrap();
        }
    }
    assert_eq!(cloud.calls(), 1);
    let row = p.pending_cloud_charges().unwrap().pop().unwrap();
    assert!(row.charged);
    assert_eq!(p.cloud_spend().unwrap().spent_micro, row.micro);
    p.resolve_cloud_charge(&row.id, true).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, row.micro);
}
