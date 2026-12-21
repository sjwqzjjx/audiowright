// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! export_book：用 Rust 写的假编码器跑完整流程（真 AAC 编码在 Swift 端测）。

mod common;

use std::sync::{Arc, Mutex};

use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, BlockState, CancelToken, ChapterStream, EncoderError,
    ExportError, ExportFileKind, ExportListener, ExportOptions, ExportPhase, ExportProgress,
    ExportSplit, ExportedFile, export_book,
};
use aw_project::Structure;
use common::{Fixture, SR, create, create_with, f32le, narrated, ready_chapter, segment_ids};

const PRIMING: u32 = 2112;

/// 假编码器：前导 + 输入每满 1024 个样本出一帧；记下每个文件收到的 PCM。
#[derive(Default)]
struct FakeEncoder {
    files: Mutex<Vec<Vec<f32>>>,
    pending: Mutex<u64>,
    fail_encode: bool,
}

impl AacFrameEncoder for FakeEncoder {
    fn begin(
        &self,
        sample_rate: u32,
        channels: u32,
        bitrate_kbps: u32,
    ) -> Result<AacEncoderSetup, EncoderError> {
        assert_eq!((channels, bitrate_kbps), (1, 64));
        self.files.lock().unwrap().push(Vec::new());
        *self.pending.lock().unwrap() = u64::from(PRIMING);
        let asc = aw_export::aac_lc_config(sample_rate, 1).unwrap();
        Ok(AacEncoderSetup {
            audio_specific_config: asc.to_vec(),
            priming_samples: PRIMING,
        })
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
        if self.fail_encode {
            return Err(EncoderError::Failed {
                message: "编码器坏了".into(),
            });
        }
        let samples = f32le(&pcm_f32le);
        let mut pending = self.pending.lock().unwrap();
        *pending += samples.len() as u64;
        self.files
            .lock()
            .unwrap()
            .last_mut()
            .unwrap()
            .extend(samples);
        let n = *pending / 1024;
        *pending %= 1024;
        Ok((0..n).map(|_| vec![0x21; 12]).collect())
    }

    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError> {
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        Ok((0..pending.div_ceil(1024))
            .map(|_| vec![0x21; 12])
            .collect())
    }
}

/// 记录进度和写完的文件；在第 `cancel_at_file` 个文件的第一个 Encoding 时可选地取消。
#[derive(Default)]
struct Progress {
    events: Mutex<Vec<ExportProgress>>,
    finished: Mutex<Vec<ExportedFile>>,
    cancel_on_encoding: Option<Arc<CancelToken>>,
    cancel_at_file: u32,
}

impl ExportListener for Progress {
    fn on_progress(&self, progress: ExportProgress) {
        if progress.phase == ExportPhase::Encoding
            && progress.file_index == self.cancel_at_file
            && let Some(c) = &self.cancel_on_encoding
        {
            c.cancel();
        }
        self.events.lock().unwrap().push(progress);
    }

    fn on_file_finished(&self, file: ExportedFile) {
        self.finished.lock().unwrap().push(file);
    }
}

fn options(dir: &std::path::Path, split: ExportSplit, srt: bool) -> ExportOptions {
    ExportOptions {
        split,
        volume_ids: None,
        out_dir: dir.to_string_lossy().into_owned(),
        bitrate_kbps: 64,
        srt,
    }
}

async fn run(
    f: &Fixture,
    opts: ExportOptions,
    enc: Arc<FakeEncoder>,
    listener: Arc<Progress>,
    cancel: Arc<CancelToken>,
) -> Result<Vec<ExportedFile>, ExportError> {
    export_book(f.project.clone(), opts, enc, listener, cancel).await
}

async fn simple(
    f: &Fixture,
    opts: ExportOptions,
) -> (Result<Vec<ExportedFile>, ExportError>, Arc<FakeEncoder>) {
    let enc = Arc::new(FakeEncoder::default());
    let r = run(
        f,
        opts,
        enc.clone(),
        Arc::new(Progress::default()),
        CancelToken::new(),
    )
    .await;
    (r, enc)
}

fn ready_all(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn title(f: &Fixture) -> String {
    f.project.summary().unwrap().title
}

#[tokio::test]
async fn playback_equals_export_pcm() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::PerChapter, false)).await;
    let files = r.expect("导出");
    assert_eq!(files.len(), 3);
    let exported = enc.files.lock().unwrap();
    for (i, c) in narrated(&f).iter().enumerate() {
        let s = ChapterStream::open(f.project.clone(), c.id, 0).unwrap();
        let mut played = Vec::new();
        loop {
            let b = s.next_block(20_000).unwrap();
            if b.state != BlockState::Audio {
                assert_eq!(b.state, BlockState::End);
                break;
            }
            played.extend(f32le(&b.pcm_f32le));
        }
        assert_eq!(played.len(), exported[i].len(), "第 {i} 章长度");
        assert!(
            played
                .iter()
                .zip(&exported[i])
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "第 {i} 章样本不同"
        );
    }
}

/// seg4b I4：全部就绪且没有失败句时，跳过失败句的播放流与导出前的 PCM 逐位相同。
#[tokio::test]
async fn skipping_playback_equals_export_pcm_when_all_ready() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::PerChapter, false)).await;
    r.expect("导出");
    let exported = enc.files.lock().unwrap();
    for (i, c) in narrated(&f).iter().enumerate() {
        let opts = aw_ffi::StreamOptions { skip_failed: true };
        let s = ChapterStream::open_with(f.project.clone(), c.id, 0, opts).unwrap();
        let mut played = Vec::new();
        loop {
            let b = s.next_block(20_000).unwrap();
            if b.state != BlockState::Audio {
                assert_eq!(b.state, BlockState::End);
                break;
            }
            played.extend(f32le(&b.pcm_f32le));
        }
        assert_eq!(played.len(), exported[i].len(), "第 {i} 章长度");
        assert!(
            played
                .iter()
                .zip(&exported[i])
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "第 {i} 章样本不同"
        );
    }
}

#[tokio::test]
async fn whole_book_m4b_chapters() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let files = r.expect("导出");
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.kind, ExportFileKind::M4b);
    assert!(
        file.path.ends_with(&format!("{}.m4b", title(&f))),
        "{}",
        file.path
    );
    assert_eq!(file.chapters.len(), 3);
    assert_eq!(file.chapters[0].title, "第一卷 少年 · 第一章 开始");
    let total = enc.files.lock().unwrap()[0].len() as u64;
    assert_eq!(
        file.duration_ms,
        (total * 1000 + u64::from(SR) / 2) / u64::from(SR)
    );
    let mut acc = 0u64;
    for (i, c) in narrated(&f).iter().enumerate() {
        let t = f.project.chapter_timeline(c.id).unwrap();
        assert!(
            file.chapters[i].start_ms.abs_diff(acc) <= i as u64,
            "第 {i} 章起点"
        );
        acc += t.duration_ms;
    }
    let bytes = std::fs::read(&file.path).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    // M2 §11-4：M4B 旁边另出同名 cue 表
    let t = title(&f);
    assert_eq!(
        names(out.path()),
        [format!("{t}.cue.txt"), format!("{t}.m4b")]
    );
}

#[tokio::test]
async fn per_chapter_files_and_srt() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::PerChapter, true)).await;
    let files = r.expect("导出");
    let t = title(&f);
    assert_eq!(
        names(out.path()),
        [
            format!("{t} - 001 第一章 开始.m4a"),
            format!("{t} - 001 第一章 开始.srt"),
            format!("{t} - 002 第二章 继续.m4a"),
            format!("{t} - 002 第二章 继续.srt"),
            format!("{t} - 003 第三章 结束.m4a"),
            format!("{t} - 003 第三章 结束.srt"),
        ]
    );
    for (file, c) in files.iter().zip(narrated(&f)) {
        assert_eq!(file.kind, ExportFileKind::M4a);
        let srt = std::fs::read_to_string(file.srt_path.as_ref().unwrap()).unwrap();
        let segs = f.project.segments(c.id, 0, 1000).unwrap();
        let spoken = segs
            .iter()
            .filter(|s| s.kind != aw_ffi::SegmentKind::Pause)
            .count();
        assert_eq!(srt.matches(" --> ").count(), spoken);
        assert!(srt.starts_with("1\n00:00:01,500 --> "), "{srt}");
        assert!(srt.contains(&segs[0].text_raw));
        let last_end = srt.lines().rfind(|l| l.contains(" --> ")).unwrap();
        let end = &last_end[17..];
        let ms: u64 = end[9..12].parse::<u64>().unwrap()
            + 1000 * end[6..8].parse::<u64>().unwrap()
            + 60_000 * end[3..5].parse::<u64>().unwrap();
        assert!(ms <= file.duration_ms, "字幕超出时长");
    }
}

#[tokio::test]
async fn existing_file_gets_suffix() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let old = out.path().join(format!("{}.m4b", title(&f)));
    std::fs::write(&old, b"old").unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, true)).await;
    let files = r.expect("导出");
    assert!(files[0].path.ends_with(&format!("{} (2).m4b", title(&f))));
    assert!(files[0].srt_path.as_ref().unwrap().ends_with(" (2).srt"));
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
}

#[tokio::test]
async fn not_ready_lists_first_ten() {
    let body: String = (0..12).map(|i| format!("第{i}句。")).collect();
    let text =
        format!("书名\n第一章 长章\n\u{3000}\u{3000}{body}\n第二章 短\n\u{3000}\u{3000}一句。\n");
    let f = create_with(&text, Structure::Volumes);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let Err(ExportError::NotReady {
        message,
        segments,
        total,
    }) = r
    else {
        panic!("应报未就绪：{r:?}");
    };
    assert_eq!(total, 15, "两个标题 + 12 + 1");
    assert_eq!(segments.len(), 10);
    assert_eq!(segments[0].chapter_title, "第一章 长章");
    assert_eq!(segments[0].segment_index, 1);
    assert_eq!(segments[9].segment_index, 10);
    assert!(
        message.contains("15") && message.contains("第一章 长章"),
        "{message}"
    );
    assert!(names(out.path()).is_empty());
}

#[tokio::test]
async fn too_many_chapters() {
    let text: String = (1..=256)
        .map(|i| format!("第{i}章 章\n\u{3000}\u{3000}正文。\n"))
        .collect();
    let f = create_with(&format!("书\n{text}"), Structure::Volumes);
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    let Err(ExportError::TooManyChapters { message }) = r else {
        panic!("应报章节太多：{r:?}");
    };
    assert!(message.contains("每卷一个文件"), "{message}");
}

#[tokio::test]
async fn cancel_removes_unfinished_file() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    let listener = Arc::new(Progress {
        cancel_on_encoding: Some(cancel.clone()),
        ..Default::default()
    });
    let enc = Arc::new(FakeEncoder::default());
    let r = run(
        &f,
        options(out.path(), ExportSplit::WholeBook, true),
        enc,
        listener,
        cancel,
    )
    .await;
    assert!(matches!(r, Err(ExportError::Cancelled { .. })), "{r:?}");
    assert!(names(out.path()).is_empty(), "{:?}", names(out.path()));
}

#[tokio::test]
async fn only_narrated_chapters() {
    let f = create();
    let chapters = narrated(&f);
    for c in &chapters[..2] {
        ready_chapter(&f, c.id, &[]);
    }
    f.project
        .set_chapter_narrate(chapters[2].id, false)
        .unwrap();
    let out = tempfile::tempdir().unwrap();
    let (r, _) = simple(&f, options(out.path(), ExportSplit::WholeBook, false)).await;
    assert_eq!(r.expect("导出")[0].chapters.len(), 2);
}

#[tokio::test]
async fn progress_events_in_order() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let listener = Arc::new(Progress::default());
    let enc = Arc::new(FakeEncoder::default());
    run(
        &f,
        options(out.path(), ExportSplit::PerVolume, false),
        enc,
        listener.clone(),
        CancelToken::new(),
    )
    .await
    .expect("导出");
    let ev = listener.events.lock().unwrap();
    let phases: Vec<(u32, u32, ExportPhase)> = ev
        .iter()
        .map(|e| (e.file_index, e.chapter_done, e.phase))
        .collect();
    use ExportPhase::*;
    assert_eq!(
        phases,
        [
            (0, 0, Measuring),
            (0, 0, Encoding),
            (0, 1, Measuring),
            (0, 1, Encoding),
            (0, 2, Writing),
            (1, 2, Measuring),
            (1, 2, Encoding),
            (1, 3, Writing),
        ]
    );
    assert!(ev.iter().all(|e| e.file_count == 2 && e.chapter_total == 3));
}

#[tokio::test]
async fn encoder_error_cleans_up() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let enc = Arc::new(FakeEncoder {
        fail_encode: true,
        ..Default::default()
    });
    let r = run(
        &f,
        options(out.path(), ExportSplit::WholeBook, true),
        enc,
        Arc::new(Progress::default()),
        CancelToken::new(),
    )
    .await;
    assert!(matches!(r, Err(ExportError::Encoder { .. })), "{r:?}");
    assert!(names(out.path()).is_empty());
}

#[tokio::test]
async fn missing_out_dir_is_invalid() {
    let f = create();
    let (r, _) = simple(
        &f,
        options(
            std::path::Path::new("/nonexistent/aw-out"),
            ExportSplit::WholeBook,
            false,
        ),
    )
    .await;
    assert!(matches!(r, Err(ExportError::Invalid { .. })), "{r:?}");
    let _ = segment_ids(&f, narrated(&f)[0].id);
}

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
