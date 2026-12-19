// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出流程：读元数据 → 分文件 → 检查就绪 → 逐文件逐章拼接、编码、写 M4B / M4A / SRT。
//!
//! 每章用和播放相同的计划与 `MasteredStream`；每 1 秒一块交给编码器。章节起点按已喂给
//! 编码器的 PCM 样本数换算（M4bWriter 写 elst 跳过 AAC 前导，展示时间轴就是 PCM 时间轴）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aw_dsp::MasteredStream;
use aw_export::{Chapter, FileKind, Gapless, M4bMeta, M4bWriter};
use aw_project::{BookInfo, SegmentKind};

use super::api::{
    AacFrameEncoder, ExportError, ExportFileKind, ExportListener, ExportOptions, ExportPhase,
    ExportProgress, ExportedChapter, ExportedFile, TOO_LARGE_HINT, UnreadySegment,
};
use super::layout::{FileChapter, FilePlan, plan_files};
use super::naming::{Reserved, reserve_base};
use super::srt::{Cue, format_srt};
use crate::assemble::{ChapterInput, Planned, load_chapter, planned_chapter};
use crate::project::Project;
use crate::render::CancelToken;

const DEFAULT_BITRATE_KBPS: u32 = 64;
/// 未就绪报错时最多列出几句。
const UNREADY_LIST_LIMIT: usize = 10;
const CHANNELS: u32 = 1;
/// 按码率预估文件大小时留的余量（AAC 实际码率会略有波动，另有容器开销）。
const SIZE_MARGIN: f64 = 1.05;

/// 按码率预估 `ms` 毫秒音频的字节数（含余量）。
fn estimated_bytes(ms: u64, bitrate_kbps: u32) -> u64 {
    (ms as f64 * f64::from(bitrate_kbps) / 8.0 * SIZE_MARGIN) as u64
}

fn too_large(name: &str, bytes: u64) -> ExportError {
    let gb = bytes as f64 / 1024f64.powi(3);
    ExportError::TooLarge {
        message: format!(
            "「{name}」预计约 {gb:.1} GB，超过 M4B 单个文件 4 GB 的上限{TOO_LARGE_HINT}"
        ),
    }
}

/// 导出要用的全部项目数据。用自己的只读连接读，不占界面共用的项目锁（读全书句子可能要几秒）。
struct Context {
    /// 导出专用的只读连接（读句子、字幕文本）。
    reader: aw_project::Project,
    project_dir: PathBuf,
    out_dir: PathBuf,
    meta_author: String,
    cover: Option<Vec<u8>>,
    files: Vec<FilePlan>,
    inputs: HashMap<i64, ChapterInput>,
    titles: HashMap<i64, String>,
    warnings: Vec<String>,
    bitrate_kbps: u32,
    srt: bool,
}

/// 封面只认 JPEG（`covr` 按 JPEG 写）。
fn read_cover(project_dir: &Path, book: &BookInfo, warnings: &mut Vec<String>) -> Option<Vec<u8>> {
    let rel = book.cover_path.as_ref()?;
    match std::fs::read(project_dir.join(rel)) {
        Ok(bytes) if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) => Some(bytes),
        Ok(_) => {
            warnings.push("封面不是 JPEG，没有写进文件".into());
            None
        }
        Err(e) => {
            warnings.push(format!(
                "读封面失败（{}），没有写进文件",
                aw_text::sys_error::io_message(&e)
            ));
            None
        }
    }
}

/// 开始读句子之前，按各章估计时长和码率预估每个文件的大小，超过上限就报错。
fn check_sizes(
    files: &[FilePlan],
    est_ms: &HashMap<i64, u64>,
    bitrate_kbps: u32,
) -> Result<(), ExportError> {
    for f in files {
        let ms: u64 = f
            .chapters
            .iter()
            .map(|c| est_ms.get(&c.chapter_id).copied().unwrap_or(0))
            .sum();
        let bytes = estimated_bytes(ms, bitrate_kbps);
        if bytes > aw_export::MAX_AUDIO_BYTES {
            return Err(too_large(&f.base_name, bytes));
        }
    }
    Ok(())
}

impl Context {
    /// 一次读章列表（带每章句数），先按估计时长预判 4 GB，再逐章读句子（每章一条按索引的查询）。
    fn load(project: &Project, opts: &ExportOptions) -> Result<Self, ExportError> {
        let out_dir = PathBuf::from(&opts.out_dir);
        if !out_dir.is_dir() {
            return Err(ExportError::Invalid {
                message: format!("输出目录不存在：{}", opts.out_dir),
            });
        }
        let reader = project.open_reader()?;
        let book = reader.book()?;
        let chapters = reader.chapters()?;
        let files = plan_files(
            &book,
            &reader.volumes()?,
            &chapters,
            opts.split,
            opts.volume_ids.as_deref(),
        )?;
        let bitrate_kbps = if opts.bitrate_kbps == 0 {
            DEFAULT_BITRATE_KBPS
        } else {
            opts.bitrate_kbps
        };
        let est_ms: HashMap<i64, u64> =
            chapters.iter().map(|c| (c.id, c.est_duration_ms)).collect();
        check_sizes(&files, &est_ms, bitrate_kbps)?;
        let mut inputs = HashMap::new();
        for c in files.iter().flat_map(|f| &f.chapters) {
            inputs.insert(c.chapter_id, load_chapter(&reader, c.chapter_id)?);
        }
        let project_dir = reader.path().to_path_buf();
        let mut warnings = Vec::new();
        let cover = read_cover(&project_dir, &book, &mut warnings);
        Ok(Self {
            reader,
            project_dir,
            out_dir,
            meta_author: book.author.unwrap_or_default(),
            cover,
            files,
            inputs,
            titles: chapters
                .into_iter()
                .map(|c| (c.id, c.display_title))
                .collect(),
            warnings,
            bitrate_kbps,
            srt: opts.srt,
        })
    }

    fn chapter_total(&self) -> u32 {
        self.files.iter().map(|f| f.chapters.len() as u32).sum()
    }

    /// 有句子没就绪就报错（一个文件都不写）。
    fn check_ready(&self) -> Result<(), ExportError> {
        let unready: Vec<UnreadySegment> = self
            .files
            .iter()
            .flat_map(|f| &f.chapters)
            .flat_map(|c| {
                let title = self.titles.get(&c.chapter_id).cloned().unwrap_or_default();
                self.inputs[&c.chapter_id]
                    .segments
                    .iter()
                    .filter(|s| s.kind != SegmentKind::Pause && s.audio_path.is_none())
                    .map(move |s| UnreadySegment {
                        chapter_id: c.chapter_id,
                        chapter_title: title.clone(),
                        segment_index: s.idx + 1,
                        segment_id: s.id,
                    })
            })
            .collect();
        let Some(first) = unready.first() else {
            return Ok(());
        };
        let total = unready.len() as u32;
        let message = format!(
            "有 {total} 句还没有合成好（或合成失败），不能导出。第一句：{} 第 {} 句",
            first.chapter_title, first.segment_index
        );
        Err(ExportError::NotReady {
            message,
            segments: unready.into_iter().take(UNREADY_LIST_LIMIT).collect(),
            total,
        })
    }
}

/// 进度计数与回调。
struct Tracker<'a> {
    listener: &'a dyn ExportListener,
    file_index: u32,
    file_count: u32,
    chapter_done: u32,
    chapter_total: u32,
}

impl Tracker<'_> {
    fn emit(&self, phase: ExportPhase) {
        self.listener.on_progress(ExportProgress {
            file_index: self.file_index,
            file_count: self.file_count,
            chapter_done: self.chapter_done,
            chapter_total: self.chapter_total,
            phase,
        });
    }
}

/// 没改名成功就删掉的临时文件（SRT 用；M4B 的临时文件由 M4bWriter 自己管）。
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 一个输出文件正在编码的状态。
struct Encoding {
    writer: M4bWriter,
    priming: u32,
    sample_rate: u32,
    pcm_samples: u64,
}

struct Job<'a> {
    ctx: &'a Context,
    encoder: &'a dyn AacFrameEncoder,
    cancel: &'a CancelToken,
}

impl Job<'_> {
    fn check_cancel(&self) -> Result<(), ExportError> {
        if self.cancel.is_cancelled() {
            return Err(ExportError::cancelled());
        }
        Ok(())
    }

    fn begin(&self, out: &Path, kind: FileKind, sample_rate: u32) -> Result<Encoding, ExportError> {
        let setup = self
            .encoder
            .begin(sample_rate, CHANNELS, self.ctx.bitrate_kbps)?;
        let asc: [u8; 2] = setup
            .audio_specific_config
            .as_slice()
            .try_into()
            .map_err(|_| ExportError::Encoder {
                message: "编码器给的 AudioSpecificConfig 不是 2 字节".into(),
            })?;
        Ok(Encoding {
            writer: M4bWriter::create_with_kind(out, sample_rate, asc, kind)?,
            priming: setup.priming_samples,
            sample_rate,
            pcm_samples: 0,
        })
    }

    /// 一章做好计划、测好响度（Measuring 阶段）。
    fn prepare(&self, chapter: &FileChapter) -> Result<std::sync::Arc<Planned>, ExportError> {
        let input = &self.ctx.inputs[&chapter.chapter_id];
        let planned = planned_chapter(&self.ctx.project_dir, input)?;
        if !planned.complete {
            return Err(ExportError::Invalid {
                message: format!("「{}」在导出过程中有句子变了，请重试", chapter.title),
            });
        }
        planned.measured(&|| self.cancel.is_cancelled())?;
        Ok(planned)
    }

    /// 拼接一章并交给编码器，累加喂入的样本数。
    fn encode_chapter(&self, planned: &Planned, enc: &mut Encoding) -> Result<(), ExportError> {
        let measured = planned.measured(&|| self.cancel.is_cancelled())?;
        let mut stream =
            MasteredStream::owned(planned.plan.clone(), planned.segments.clone(), measured);
        while let Some(block) = stream.next_block(enc.sample_rate as usize)? {
            self.check_cancel()?;
            enc.pcm_samples += block.len() as u64;
            let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
            enc.writer.push_frames(&self.encoder.encode(bytes)?)?;
        }
        Ok(())
    }

    /// 本章每个有声句一条字幕（时间加上章起点）。
    fn cues(
        &self,
        chapter_id: i64,
        planned: &Planned,
        offset_ms: u64,
    ) -> Result<Vec<Cue>, ExportError> {
        let texts: HashMap<i64, (SegmentKind, String)> = self
            .ctx
            .reader
            .segments(chapter_id, 0, u32::MAX)?
            .into_iter()
            .map(|s| (s.id, (s.kind, s.text_raw)))
            .collect();
        Ok(planned
            .plan
            .timeline
            .iter()
            .filter_map(|e| match texts.get(&e.segment_id) {
                Some((SegmentKind::Pause, _)) | None => None,
                Some((_, text)) => Some(Cue {
                    start_ms: offset_ms + e.start_ms,
                    end_ms: offset_ms + e.end_ms,
                    text: text.clone(),
                }),
            })
            .collect())
    }
}

/// 输出路径：同名的 m4b/m4a 和 srt 都不存在，并已用占位文件占住。
fn output_paths(
    ctx: &Context,
    plan: &FilePlan,
) -> Result<(PathBuf, Option<PathBuf>, Reserved), ExportError> {
    let ext = match plan.kind {
        FileKind::M4b => "m4b",
        FileKind::M4a => "m4a",
    };
    let exts: &[&str] = if ctx.srt { &[ext, "srt"] } else { &[ext] };
    let (base, reserved) = reserve_base(&ctx.out_dir, &plan.base_name, exts)?;
    let out = ctx.out_dir.join(format!("{base}.{ext}"));
    let srt = ctx.srt.then(|| ctx.out_dir.join(format!("{base}.srt")));
    Ok((out, srt, reserved))
}

fn write_file(
    job: &Job,
    plan: &FilePlan,
    tracker: &mut Tracker,
) -> Result<ExportedFile, ExportError> {
    let (out, srt_path, reserved) = output_paths(job.ctx, plan)?;
    let mut enc: Option<Encoding> = None;
    let mut chapters = Vec::new();
    let mut cues = Vec::new();
    let mut warnings = job.ctx.warnings.clone();
    for ch in &plan.chapters {
        job.check_cancel()?;
        tracker.emit(ExportPhase::Measuring);
        let planned = job.prepare(ch)?;
        warnings.extend(
            planned
                .plan
                .warnings
                .iter()
                .map(|w| format!("{}：{w}", ch.title)),
        );
        if planned.plan.total_samples == 0 {
            warnings.push(format!("「{}」没有声音，已跳过", ch.title));
            tracker.chapter_done += 1;
            continue;
        }
        let e = match &mut enc {
            Some(e) => e,
            None => enc.insert(job.begin(&out, plan.kind, planned.sample_rate())?),
        };
        if e.sample_rate != planned.sample_rate() {
            return Err(ExportError::Invalid {
                message: format!(
                    "「{}」的采样率和前面的章不一样，不能放进同一个文件",
                    ch.title
                ),
            });
        }
        let chapter_ms = planned.samples_to_ms(planned.plan.total_samples);
        let projected = e.writer.audio_bytes() + estimated_bytes(chapter_ms, job.ctx.bitrate_kbps);
        if projected > aw_export::MAX_AUDIO_BYTES {
            return Err(too_large(&plan.base_name, projected));
        }
        tracker.emit(ExportPhase::Encoding);
        let start_ms = e.pcm_samples * 1000 / u64::from(e.sample_rate);
        chapters.push(ExportedChapter {
            chapter_id: ch.chapter_id,
            title: ch.title.clone(),
            start_ms,
        });
        if job.ctx.srt {
            cues.extend(job.cues(ch.chapter_id, &planned, start_ms)?);
        }
        job.encode_chapter(&planned, e)?;
        tracker.chapter_done += 1;
    }
    let enc = enc.ok_or_else(|| ExportError::Nothing {
        message: format!("「{}」里没有任何声音", plan.meta_title),
    })?;
    tracker.emit(ExportPhase::Writing);
    let file = finish_file(job, plan, enc, &out, srt_path, chapters, &cues, warnings)?;
    reserved.commit();
    Ok(file)
}

#[allow(clippy::too_many_arguments)]
fn finish_file(
    job: &Job,
    plan: &FilePlan,
    mut enc: Encoding,
    out: &Path,
    srt_path: Option<PathBuf>,
    chapters: Vec<ExportedChapter>,
    cues: &[Cue],
    warnings: Vec<String>,
) -> Result<ExportedFile, ExportError> {
    enc.writer.push_frames(&job.encoder.finish()?)?;
    job.check_cancel()?;
    enc.writer.set_gapless(Gapless {
        priming_samples: enc.priming,
        valid_samples: enc.pcm_samples,
    });
    let srt_temp = match &srt_path {
        Some(p) => {
            let temp = TempFile(p.with_extension("srt.partial"));
            std::fs::write(&temp.0, format_srt(cues))?;
            Some(temp)
        }
        None => None,
    };
    let marks: Vec<Chapter> = match plan.kind {
        FileKind::M4b => chapters
            .iter()
            .map(|c| Chapter {
                title: c.title.clone(),
                start_ms: c.start_ms,
            })
            .collect(),
        FileKind::M4a => Vec::new(),
    };
    let meta = M4bMeta {
        title: plan.meta_title.clone(),
        author: job.ctx.meta_author.clone(),
        cover: job.ctx.cover.clone(),
        ..M4bMeta::default()
    };
    enc.writer.finish(&marks, &meta)?;
    if let (Some(temp), Some(dest)) = (&srt_temp, &srt_path)
        && let Err(e) = std::fs::rename(&temp.0, dest)
    {
        let _ = std::fs::remove_file(out);
        return Err(e.into());
    }
    let rate = u64::from(enc.sample_rate);
    Ok(ExportedFile {
        path: out.to_string_lossy().into_owned(),
        kind: match plan.kind {
            FileKind::M4b => ExportFileKind::M4b,
            FileKind::M4a => ExportFileKind::M4a,
        },
        duration_ms: (enc.pcm_samples * 1000 + rate / 2) / rate,
        chapters,
        srt_path: srt_path.map(|p| p.to_string_lossy().into_owned()),
        warnings,
    })
}

/// `export_book` 的同步主体（在 blocking 线程上跑）。
pub(crate) fn export(
    project: &Project,
    opts: &ExportOptions,
    encoder: &dyn AacFrameEncoder,
    listener: &dyn ExportListener,
    cancel: &CancelToken,
) -> Result<Vec<ExportedFile>, ExportError> {
    if cancel.is_cancelled() {
        return Err(ExportError::cancelled());
    }
    let ctx = Context::load(project, opts)?;
    ctx.check_ready()?;
    let job = Job {
        ctx: &ctx,
        encoder,
        cancel,
    };
    let mut tracker = Tracker {
        listener,
        file_index: 0,
        file_count: ctx.files.len() as u32,
        chapter_done: 0,
        chapter_total: ctx.chapter_total(),
    };
    let mut done = Vec::new();
    for (i, plan) in ctx.files.iter().enumerate() {
        tracker.file_index = i as u32;
        let file = write_file(&job, plan, &mut tracker)?;
        listener.on_file_finished(file.clone());
        done.push(file);
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use super::*;
    use crate::export::ExportSplit;

    const BOOK: &str = "测试书\n第一章 开始\n\u{3000}\u{3000}天气很好。他说：“走吧。”\n\
        第二章 继续\n\u{3000}\u{3000}第二章正文。又一句。\n";

    fn fixture(dir: &Path) -> Arc<Project> {
        let src = dir.join("书.txt");
        std::fs::write(&src, BOOK).unwrap();
        let book = aw_import::open_source(&src).unwrap();
        let path = dir.join("书.awproj");
        let opts = aw_project::CreateOptions {
            structure: aw_project::Structure::Flat,
            language: None,
        };
        aw_project::create_project(&book, &path, &opts, &mut |_| {}, &AtomicBool::new(false))
            .unwrap();
        Project::open(path.to_string_lossy().into_owned()).unwrap()
    }

    /// 跨段 I-3：导出读句子期间不占界面共用的项目锁（用自己的只读连接）。
    #[test]
    fn loading_does_not_hold_the_shared_project_lock() {
        let dir = tempfile::tempdir().unwrap();
        let project = fixture(dir.path());
        let opts = ExportOptions {
            split: ExportSplit::WholeBook,
            volume_ids: None,
            out_dir: dir.path().to_string_lossy().into_owned(),
            bitrate_kbps: 64,
            srt: false,
        };
        // 模拟界面正在用这条连接（翻页、查状态）
        let guard = project.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let p = Arc::clone(&project);
        std::thread::spawn(move || {
            let _ = tx.send(Context::load(&p, &opts).map(|c| c.inputs.len()));
        });
        let loaded = rx.recv_timeout(Duration::from_secs(5));
        drop(guard);
        let n = loaded.expect("导出加载在等界面共用的项目锁").unwrap();
        assert_eq!(n, 2);
    }
}
