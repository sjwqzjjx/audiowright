// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! export_book 的生命周期：同目录并发导出、中途取消、体积预检、丢弃 future、
//! 缓存占用统计、快照在重开 / 编辑 / 清理后仍可用、清理只保留在用的导出与历史。

mod common;
mod export_common;

use std::sync::{Arc, Mutex};

use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportError, ExportSplit,
    export_book,
};
use common::{Fixture, SR, create, narrated, segment_ids};
use export_common::*;

/// 第一次 encode 时停下，等测试放行（用来让两个导出交错）。
struct GatedEncoder {
    inner: FakeEncoder,
    started: std::sync::mpsc::SyncSender<()>,
    gate: Mutex<std::sync::mpsc::Receiver<()>>,
    waited: Mutex<bool>,
}

impl AacFrameEncoder for GatedEncoder {
    fn begin(
        &self,
        sample_rate: u32,
        channels: u32,
        bitrate_kbps: u32,
    ) -> Result<AacEncoderSetup, EncoderError> {
        self.inner.begin(sample_rate, channels, bitrate_kbps)
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        let mut waited = self.waited.lock().unwrap();
        if !*waited {
            *waited = true;
            self.started.send(()).unwrap();
            self.gate.lock().unwrap().recv().unwrap();
        }
        drop(waited);
        self.inner.encode(pcm_f32le)
    }

    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError> {
        self.inner.finish()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_exports_to_same_dir_do_not_collide() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
    let (gate_tx, gate_rx) = std::sync::mpsc::sync_channel(1);
    let gated = Arc::new(GatedEncoder {
        inner: FakeEncoder::default(),
        started: started_tx,
        gate: Mutex::new(gate_rx),
        waited: Mutex::new(false),
    });
    let first = tokio::spawn(export_book(
        f.project.clone(),
        options(out.path(), ExportSplit::WholeBook, true),
        gated,
        Arc::new(Progress::default()),
        CancelToken::new(),
    ));
    // 第一个导出已经开始写文件、停在编码里；第二个导出到同一目录并写完
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let (second, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, true)).await;
    gate_tx.send(()).unwrap();
    let first = first.await.unwrap();
    let a = &first.expect("第一个导出")[0];
    let b = &second.expect("第二个导出")[0];
    assert_ne!(a.path, b.path, "两个导出不能写同一个文件");
    assert_ne!(a.srt_path, b.srt_path);
    for p in [&a.path, &b.path] {
        assert_eq!(&std::fs::read(p).unwrap()[4..8], b"ftyp", "{p}");
    }
    let t = title(&f);
    assert_eq!(
        names(out.path()),
        [
            format!("{t} (2).cue.txt"),
            format!("{t} (2).m4b"),
            format!("{t} (2).srt"),
            format!("{t}.cue.txt"),
            format!("{t}.m4b"),
            format!("{t}.srt"),
        ]
    );
}

#[tokio::test]
async fn cancel_after_first_file_reports_finished_files() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    let listener = Arc::new(Progress {
        cancel_on_encoding: Some(cancel.clone()),
        cancel_at_file: 1,
        ..Default::default()
    });
    let r = run(
        &f,
        options(out.path(), ExportSplit::PerChapter, true),
        Arc::new(FakeEncoder::default()),
        listener.clone(),
        cancel,
    )
    .await;
    assert!(matches!(r, Err(ExportError::Cancelled { .. })), "{r:?}");
    let finished = listener.finished.lock().unwrap();
    assert_eq!(finished.len(), 1, "第一个文件写完了，要告诉调用方");
    let first = &finished[0];
    assert!(std::path::Path::new(&first.path).is_file());
    let srt = first.srt_path.clone().unwrap();
    let name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(names(out.path()), [name(&first.path), name(&srt)]);
}

#[tokio::test]
async fn finished_files_reported_on_success() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let listener = Arc::new(Progress::default());
    let files = run(
        &f,
        options(out.path(), ExportSplit::PerChapter, false),
        Arc::new(FakeEncoder::default()),
        listener.clone(),
        CancelToken::new(),
    )
    .await
    .expect("导出");
    assert_eq!(*listener.finished.lock().unwrap(), files);
}

/// 接受任意码率、记下 begin 次数的编码器。
#[derive(Default)]
struct AnyRateEncoder {
    begins: Mutex<u32>,
    inner: FakeEncoder,
}

impl AacFrameEncoder for AnyRateEncoder {
    fn begin(&self, sample_rate: u32, c: u32, _kbps: u32) -> Result<AacEncoderSetup, EncoderError> {
        *self.begins.lock().unwrap() += 1;
        self.inner.begin(sample_rate, c, 64)
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        self.inner.encode(pcm_f32le)
    }

    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError> {
        self.inner.finish()
    }
}

/// 把每章的估计时长改成 30 小时（直接改库：真要做这么长的测试书太慢）。
fn stretch_estimates(f: &Fixture) {
    let db = rusqlite::Connection::open(f.path.join("project.sqlite")).expect("打开库");
    db.execute(
        "UPDATE chapter SET est_duration_ms = ?1",
        [30 * 3_600_000i64],
    )
    .expect("改估计时长");
}

#[tokio::test]
async fn too_large_is_reported_before_encoding() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let enc = Arc::new(AnyRateEncoder::default());
    let mut opts = options(out.path(), ExportSplit::WholeBook, true);
    // 每章估计 30 小时、320 kbps：预估远超 4 GB（码率本身必须在 8～320 kbps 之间）
    stretch_estimates(&f);
    opts.bitrate_kbps = 320;
    let r = export_book(
        f.project.clone(),
        opts,
        enc.clone(),
        Arc::new(Progress::default()),
        CancelToken::new(),
    )
    .await;
    let Err(ExportError::TooLarge { message }) = r else {
        panic!("应提前报文件太大：{r:?}");
    };
    assert!(message.contains("4 GB"), "{message}");
    assert!(
        message.contains("每章一个文件") || message.contains("降低码率"),
        "{message}"
    );
    assert_eq!(*enc.begins.lock().unwrap(), 0, "不应开始编码");
    assert!(names(out.path()).is_empty());
}

/// 跨段 I-3：文件太大要在读全书句子、检查就绪之前就报（只用各章估计时长）。
#[tokio::test]
async fn too_large_is_reported_before_readiness_check() {
    let f = create();
    // 一句都没合成：旧流程先读完全部句子报“未就绪”，用户改完再导出才知道文件太大
    let out = tempfile::tempdir().unwrap();
    let mut opts = options(out.path(), ExportSplit::WholeBook, false);
    stretch_estimates(&f);
    opts.bitrate_kbps = 320;
    let (r, _) = simple(&f, opts).await;
    let Err(ExportError::TooLarge { message }) = r else {
        panic!("应先报文件太大：{r:?}");
    };
    assert!(message.contains("4 GB"), "{message}");
}

/// 第一次 encode 时报告“开始了”，然后等取消令牌被触发（最多 5 秒）。
struct WaitCancelEncoder {
    inner: FakeEncoder,
    started: Mutex<Option<std::sync::mpsc::SyncSender<()>>>,
    cancel: Arc<CancelToken>,
}

impl AacFrameEncoder for WaitCancelEncoder {
    fn begin(&self, r: u32, c: u32, k: u32) -> Result<AacEncoderSetup, EncoderError> {
        self.inner.begin(r, c, k)
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        if let Some(tx) = self.started.lock().unwrap().take() {
            tx.send(()).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !self.cancel.is_cancelled() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        self.inner.encode(pcm_f32le)
    }

    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError> {
        self.inner.finish()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_export_future_cancels_export() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let enc = Arc::new(WaitCancelEncoder {
        inner: FakeEncoder::default(),
        started: Mutex::new(Some(tx)),
        cancel: cancel.clone(),
    });
    let fut = export_book(
        f.project.clone(),
        options(out.path(), ExportSplit::WholeBook, true),
        enc,
        Arc::new(Progress::default()),
        cancel.clone(),
    );
    let started = tokio::task::spawn_blocking(move || rx.recv().unwrap());
    // 导出开始编码后丢掉它的 future（相当于调用方的任务被取消）
    tokio::select! {
        r = fut => panic!("不应先完成：{r:?}"),
        _ = started => {}
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !(cancel.is_cancelled() && names(out.path()).is_empty()) {
        assert!(
            std::time::Instant::now() < deadline,
            "丢掉 future 后导出没有停：cancelled={} files={:?}",
            cancel.is_cancelled(),
            names(out.path())
        );
        tokio::task::spawn_blocking(|| std::thread::sleep(std::time::Duration::from_millis(10)))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn already_cancelled_token_stops_before_anything() {
    let f = create();
    let out = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    // 句子都没就绪：先看到取消，而不是 NotReady
    let r = run(
        &f,
        options(out.path(), ExportSplit::WholeBook, false),
        Arc::new(FakeEncoder::default()),
        Arc::new(Progress::default()),
        cancel,
    )
    .await;
    assert!(matches!(r, Err(ExportError::Cancelled { .. })), "{r:?}");
}

/// 跨段 I-4：项目的缓存占用（界面“清理缓存”用），不需要渲染器在跑。
#[test]
fn project_cache_usage_counts_orphans() {
    let f = create();
    ready_all(&f);
    let before = f.project.cache_usage().unwrap();
    assert!(before.total_bytes > 0);
    assert_eq!(before.reclaimable_bytes, 0);
    let orphan = aw_project::cache_file(&f.path, &"ef".repeat(32));
    std::fs::create_dir_all(orphan.parent().unwrap()).unwrap();
    std::fs::write(&orphan, vec![0u8; 1000]).unwrap();
    let after = f.project.cache_usage().unwrap();
    assert_eq!(after.reclaimable_bytes, 1000);
    assert_eq!(after.reclaimable_files, 1);
    assert_eq!(after.total_bytes, before.total_bytes + 1000);
}

/// 第一章编码时重开项目，改后面的字幕、替换同键音频并执行清理。
/// 旧版音频与字幕都要和没有并发编辑的那次导出相同。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn snapshot_survives_reopen_edit_cache_replacement_and_gc() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let opts = || options(out.path(), ExportSplit::WholeBook, true);
    let (baseline, reference) = simple(&f, opts()).await;
    let baseline = baseline.unwrap().remove(0);
    let (started, ready) = std::sync::mpsc::sync_channel(1);
    let (resume, gate) = std::sync::mpsc::sync_channel(1);
    let encoder = Arc::new(GatedEncoder {
        inner: FakeEncoder::default(),
        started,
        gate: Mutex::new(gate),
        waited: Mutex::new(false),
    });
    let task = tokio::spawn(export_book(
        f.project.clone(),
        opts(),
        encoder.clone(),
        Arc::new(Progress::default()),
        CancelToken::new(),
    ));
    ready
        .recv_timeout(std::time::Duration::from_secs(15))
        .expect("等到首章编码");
    let project = aw_project::Project::open(&f.path).unwrap();
    let last = narrated(&f).last().unwrap().id;
    let ids = segment_ids(&f, last);
    let id = *ids.last().unwrap();
    let key = project.candidate(id).unwrap().render_key.unwrap();
    let wav = aw_project::cache_file(&f.path, &key);
    project.update_segment_text(id, "新版本最后一句。").unwrap();
    assert!(project.edit_revision().unwrap() > baseline.revision);
    // 模拟历史淘汰，保证仅导出任务持有原键。
    let db = rusqlite::Connection::open(f.path.join("project.sqlite")).unwrap();
    db.execute("DELETE FROM history_audio WHERE cache_key=?1", [&key])
        .unwrap();
    db.execute(
        "UPDATE segment SET render_key=NULL WHERE render_key=?1",
        [&key],
    )
    .unwrap();
    let cache = aw_render::AudioCache::new(&f.path);
    let orphan = "bc".repeat(32);
    cache.write(&orphan, SR, &[0; 64]).unwrap();
    let gc = || {
        let _guard = project.lock_cache_cleanup().unwrap();
        cache
            .gc(&project.referenced_render_keys().unwrap())
            .unwrap();
    };
    gc();
    assert!(wav.is_file());
    assert!(!cache.path(&orphan).exists());
    // 同键原子替换必须保留已经冻结的旧素材。
    cache.write(&key, SR, &[0; 64]).unwrap();
    resume.send(()).unwrap();
    let actual = task.await.unwrap().unwrap().remove(0);
    assert_eq!(actual.revision, baseline.revision);
    assert_eq!(actual.project_frames, baseline.project_frames);
    assert_eq!(actual.chapters, baseline.chapters);
    assert_eq!(
        std::fs::read(actual.srt_path.unwrap()).unwrap(),
        std::fs::read(baseline.srt_path.unwrap()).unwrap()
    );
    assert!(encoder.inner.files.lock().unwrap()[0] == reference.files.lock().unwrap()[0]);
    gc();
    assert!(!wav.exists(), "任务退出应释放缓存引用");
}

#[test]
fn cleanup_preserves_only_live_exports_and_history_across_reopen() {
    let f = create();
    let cache = aw_render::AudioCache::new(&f.path);
    let history = "cd".repeat(32);
    let live = "ab".repeat(32);
    for key in [&history, &live] {
        cache.write(key, SR, &[0; 64]).unwrap();
    }
    let db = rusqlite::Connection::open(f.path.join("project.sqlite")).unwrap();
    db.execute("INSERT INTO edit_log(label) VALUES('改一句')", [])
        .unwrap();
    db.execute(
        "INSERT INTO history_audio(edit_id,cache_key) VALUES(last_insert_rowid(),?1)",
        [&history],
    )
    .unwrap();
    let p = aw_project::Project::open(&f.path).unwrap();
    let lease = |key: &str| {
        let _guard = p.lock_cache_cleanup().unwrap();
        let mut paths = [cache.path(key), cache.path(key)];
        let pin = p.freeze_export_audio(&mut paths.iter_mut()).unwrap();
        assert_eq!(paths[0], paths[1]);
        assert!(paths[0].is_file());
        pin
    };
    let first = lease(&live);
    let second = lease(&live);
    drop(first);
    let stale = f
        .path
        .join("cache/exports")
        .join(format!("snapshot-{}", "b".repeat(32)));
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(stale.join("active"), []).unwrap();
    std::fs::write(stale.join("stale.wav"), []).unwrap();
    let gc = || {
        let reopened = aw_project::Project::open(&f.path).unwrap();
        let _guard = reopened.lock_cache_cleanup().unwrap();
        cache
            .gc(&reopened.referenced_render_keys().unwrap())
            .unwrap()
            .removed_files
    };
    assert_eq!(gc(), 0);
    assert!(!stale.exists());
    assert_eq!(f.project.cache_usage().unwrap().reclaimable_files, 0);
    drop(second);
    assert_eq!(gc(), 1);
    assert!(cache.path(&history).is_file());
    assert!(!cache.path(&live).exists());
    db.execute("DELETE FROM history_audio", []).unwrap();
    assert_eq!(gc(), 1);
}

#[test]
fn export_reads_revision_and_segments_in_one_transaction() {
    let f = create();
    ready_all(&f);
    let ch = narrated(&f)[1].id;
    let reader = aw_project::Project::open_read_only(&f.path).unwrap();
    let writer = aw_project::Project::open(&f.path).unwrap();
    reader
        .read_export_snapshot(|revision| {
            let before = reader.assembly_segments(ch)?;
            writer.update_segment_text(before.last().unwrap().id, "另一窗口的新句。")?;
            assert!(writer.edit_revision()? > revision);
            assert_eq!(reader.edit_revision()?, revision);
            assert_eq!(before, reader.assembly_segments(ch)?);
            Ok::<_, aw_project::ProjectError>(())
        })
        .unwrap();
    assert_eq!(
        reader.edit_revision().unwrap(),
        writer.edit_revision().unwrap()
    );
}
