// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出流程：读元数据 → 分文件 → 检查就绪 → 逐文件逐章拼接、编码、写 M4B / M4A / SRT。
//!
//! 与播放共用计划和母带，按交付声道测量，最多每秒一块交给编码器。
//! 章节起点按工程帧累计，M4bWriter 通过编辑列表和预滚分组跳过 AAC 前导。

mod prepare;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aw_dsp::{ConvertedStream, MasteredStream, OutputMeter, PROJECT_RATE, resampled_len};
use aw_export::{Chapter, FileKind, Gapless, M4bMeta, M4bWriter, format_cue};
use aw_project::SegmentKind;

use super::MixedMaster;
use super::api::{
    AacFrameEncoder, ExportError, ExportFileKind, ExportListener, ExportOptions, ExportPhase,
    ExportProgress, ExportedChapter, ExportedFile, UnreadySegment,
};
use super::layout::{FilePlan, plan_files};
use super::mastering::{
    OutputFormat, estimated_bytes, low_bitrate_warning, master_spec, mixed_spec, too_large,
};
use super::naming::{Reserved, reserve_base};
use super::settings::{self, ExportSettings, LoudnessPreset};
use super::srt::{Cue, format_srt};
use crate::assemble::{ChapterInput, Planned, load_chapter};
use crate::project::Project;
use crate::render::CancelToken;

/// 未就绪报错时最多列出几句。
const UNREADY_LIST_LIMIT: usize = 10;

/// 导出要用的全部项目数据。用自己的只读连接读，不占界面共用的项目锁（读全书句子可能要几秒）。
struct Context {
    revision: i64,
    out_dir: PathBuf,
    /// 导入时的书名（文件的元数据标题以它开头时换成设置里的书名）。
    book_title: String,
    settings: ExportSettings,
    cover: Option<Vec<u8>>,
    files: Vec<FilePlan>,
    inputs: HashMap<i64, ChapterInput>,
    titles: HashMap<i64, String>,
    warnings: Vec<String>,
    bitrate_kbps: u32,
    srt: bool,
}

/// 读设置里选的封面；读不出或不是 JPEG / PNG 时不写封面，给一条警告。
fn read_cover(path: Option<PathBuf>, warnings: &mut Vec<String>) -> Option<Vec<u8>> {
    let path = path?;
    match std::fs::read(&path) {
        Ok(bytes) if aw_export::cover_format(&bytes).is_some() => Some(bytes),
        Ok(_) => {
            warnings.push("封面不是 JPEG 或 PNG，没有写进文件".into());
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

/// 文件的元数据标题：M4B 的标题以导入书名开头（整本“书名”、每卷“书名 · 卷名”），换成设置里的书名。
/// 每章一个的 M4A 标题是章名，不换（章名可能恰好以书名开头）；导入书名或新书名为空时也不换。
fn retitle(kind: FileKind, meta_title: &str, book_title: &str, title: &str) -> String {
    if kind != FileKind::M4b || book_title.is_empty() || title.is_empty() {
        return meta_title.to_string();
    }
    match meta_title.strip_prefix(book_title) {
        Some(rest) => format!("{title}{rest}"),
        None => meta_title.to_string(),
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
    fn load(
        reader: &aw_project::Project,
        revision: i64,
        opts: &ExportOptions,
    ) -> Result<Self, ExportError> {
        let out_dir = PathBuf::from(&opts.out_dir);
        if !out_dir.is_dir() {
            return Err(ExportError::Invalid {
                message: format!("输出目录不存在：{}", opts.out_dir),
            });
        }
        let book = reader.book()?;
        let chapters = reader.chapters()?;
        let files = plan_files(
            &book,
            &reader.volumes()?,
            &chapters,
            opts.split,
            opts.volume_ids.as_deref(),
        )?;
        let stored = settings::load(reader)?;
        // 0 表示用书上保存的码率（没保存过时 64）
        let bitrate_kbps = if opts.bitrate_kbps == 0 {
            stored.settings.bitrate_kbps
        } else {
            opts.bitrate_kbps
        };
        settings::check_bitrate(bitrate_kbps)
            .map_err(|message| ExportError::Invalid { message })?;
        let est_ms: HashMap<i64, u64> =
            chapters.iter().map(|c| (c.id, c.est_duration_ms)).collect();
        check_sizes(&files, &est_ms, bitrate_kbps)?;
        let mut inputs = HashMap::new();
        for c in files.iter().flat_map(|f| &f.chapters) {
            inputs.insert(c.chapter_id, load_chapter(reader, c.chapter_id)?);
        }
        let project_dir = reader.path().to_path_buf();
        let mut warnings = Vec::new();
        let cover_path = settings::cover_file(&stored, &project_dir, stored.settings.cover);
        let cover = read_cover(cover_path, &mut warnings);
        Ok(Self {
            revision,
            out_dir,
            book_title: book.title,
            settings: stored.settings,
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
    /// 文件内累计的 48 kHz 工程帧，跨章不经过毫秒取整。
    project_frames: u64,
    /// 输出采样率与声道数。
    sample_rate: u32,
    channels: u32,
    /// 已交给编码器的输出帧数（每声道，输出采样率）。
    pcm_samples: u64,
}

impl Encoding {
    fn format(&self, bitrate_kbps: u32) -> OutputFormat {
        OutputFormat {
            sample_rate: self.sample_rate,
            channels: self.channels,
            bitrate_kbps,
        }
    }
}

/// 一章的输出流：输出采样率等于章采样率时原样（限幅在章采样率上，与 M1 逐位相同），
/// 否则先增益、再重采样、最后在输出采样率上限幅。
enum ChapterStream {
    Mixed(Box<MixedMaster>),
    Direct(Box<MasteredStream<'static, aw_dsp::WavSource>>),
    Converted(Box<ConvertedStream<'static, aw_dsp::WavSource>>),
}

impl ChapterStream {
    fn next_block(&mut self, max: usize) -> Result<Option<Vec<f32>>, aw_dsp::DspError> {
        match self {
            Self::Mixed(s) => s.next_block(max),
            Self::Direct(s) => s.next_block(max),
            Self::Converted(s) => s.next_block(max),
        }
    }
}

/// 交错小端 f32。已混合的声道原样传输，只有旧单声道转双单声道时才复制样本。
fn interleaved_le(block: &[f32], copies: u32) -> Vec<u8> {
    block
        .iter()
        .flat_map(|v| std::iter::repeat_n(v.to_le_bytes(), copies as usize))
        .flatten()
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Version {
    Original,
    Mix,
    Voice,
}

struct Job<'a> {
    version: Version,
    ctx: &'a Context,
    encoder: &'a dyn AacFrameEncoder,
    cancel: &'a CancelToken,
    accept_mix_issues: bool,
}

impl Job<'_> {
    fn check_cancel(&self) -> Result<(), ExportError> {
        if self.cancel.is_cancelled() {
            return Err(ExportError::cancelled());
        }
        Ok(())
    }

    fn begin(&self, out: &Path, kind: FileKind) -> Result<Encoding, ExportError> {
        let sample_rate = self.ctx.settings.sample_rate.hz();
        let channels = self.ctx.settings.channels.count();
        let setup = self
            .encoder
            .begin(sample_rate, channels, self.ctx.bitrate_kbps)?;
        let asc: [u8; 2] = setup
            .audio_specific_config
            .as_slice()
            .try_into()
            .map_err(|_| ExportError::Encoder {
                message: "编码器给的 AudioSpecificConfig 不是 2 字节".into(),
            })?;
        if asc != aw_export::aac_lc_config(sample_rate, channels as u8)? {
            return Err(ExportError::Encoder {
                message: "AAC 配置与请求的采样率或声道数不符".into(),
            });
        }
        Ok(Encoding {
            writer: M4bWriter::create_with_kind(out, sample_rate, asc, kind)?,
            priming: setup.priming_samples,
            project_frames: 0,
            sample_rate,
            channels,
            pcm_samples: 0,
        })
    }

    /// 按响度预设拼接一章并交给编码器，累加喂入的样本数；返回没达到预设要求的项（中文）。
    fn encode_chapter(
        &self,
        planned: &Planned,
        levels: aw_dsp::ChapterLevels,
        enc: &mut Encoding,
    ) -> Result<Vec<String>, ExportError> {
        let preset = self.ctx.settings.loudness;
        let fmt = enc.format(self.ctx.bitrate_kbps);
        let end = enc.project_frames + planned.plan.total_frames;
        let out_end = resampled_len(end, PROJECT_RATE, enc.sample_rate);
        let target = out_end - enc.pcm_samples;
        let bus = self.version != Version::Original;
        let mut stream = if bus {
            ChapterStream::Mixed(Box::new(MixedMaster::export(
                planned,
                enc.channels,
                levels,
                mixed_spec(preset, fmt),
                enc.sample_rate,
                target,
            )?))
        } else {
            let spec = master_spec(preset, fmt);
            let mastered = MasteredStream::owned_with_spec(
                planned.plan.clone(),
                planned.segments.clone(),
                levels,
                spec,
            );
            if enc.sample_rate == planned.sample_rate() {
                ChapterStream::Direct(Box::new(mastered))
            } else {
                ChapterStream::Converted(Box::new(ConvertedStream::new(
                    mastered.without_limiter(),
                    enc.sample_rate,
                    target,
                    spec,
                )?))
            }
        };
        let channels = if bus { enc.channels } else { 1 };
        // 交错缓冲区每秒含 rate × channels 个样本，底噪窗口仍是 50 ms。
        let mut meter =
            (preset == LoudnessPreset::Acx).then(|| OutputMeter::new(enc.sample_rate * channels));
        while let Some(block) = stream.next_block(enc.sample_rate as usize)? {
            self.check_cancel()?;
            if let Some(m) = meter.as_mut() {
                m.feed(&block);
            }
            enc.pcm_samples += block.len() as u64 / u64::from(channels);
            let bytes = interleaved_le(&block, enc.channels / channels);
            enc.writer.push_frames(&self.encoder.encode(bytes)?)?;
        }
        if enc.pcm_samples != out_end {
            return Err(ExportError::Invalid {
                message: format!(
                    "音频帧数不符，预计 {out_end} 帧，实际 {} 帧",
                    enc.pcm_samples
                ),
            });
        }
        enc.project_frames = end;
        Ok(meter.map_or_else(Vec::new, |m| preset.dsp().check(&m.stats())))
    }

    /// 字幕与章标使用同一工程零点，最后一步才截到毫秒。
    fn cues(&self, chapter_id: i64, planned: &Planned, offset: u64) -> Vec<Cue> {
        let segments = &self.ctx.inputs[&chapter_id].segments;
        planned
            .plan
            .timeline
            .iter()
            .zip(segments)
            .filter(|(_, s)| s.kind != SegmentKind::Pause)
            .map(|(e, s)| {
                debug_assert_eq!(e.segment_id, s.id);
                Cue {
                    start_ms: project_ms(offset + e.start_frame),
                    end_ms: project_ms(offset + e.end_frame),
                    text: s.text_raw.clone(),
                }
            })
            .collect()
    }
}

fn project_ms(frame: u64) -> u64 {
    frame / u64::from(PROJECT_RATE / 1000)
}

/// cue 表的扩展名（`<名>.cue.txt`）。
const CUE_EXT: &str = "cue.txt";

/// 一个输出文件的各个路径。
struct OutputPaths {
    audio: PathBuf,
    srt: Option<PathBuf>,
    /// 只有 M4B 才写 cue 表（每章一个的 M4A 只有一章）。
    cue: Option<PathBuf>,
}

/// 输出路径：同名的 m4b/m4a、srt、cue.txt 都不存在，并已用占位文件占住。
fn output_paths(ctx: &Context, plan: &FilePlan) -> Result<(OutputPaths, Reserved), ExportError> {
    let ext = match plan.kind {
        FileKind::M4b => "m4b",
        FileKind::M4a => "m4a",
    };
    let cue = plan.kind == FileKind::M4b;
    let mut exts = vec![ext];
    if ctx.srt {
        exts.push("srt");
    }
    if cue {
        exts.push(CUE_EXT);
    }
    let (base, reserved) = reserve_base(&ctx.out_dir, &plan.base_name, &exts)?;
    let at = |e: &str| ctx.out_dir.join(format!("{base}.{e}"));
    let paths = OutputPaths {
        audio: at(ext),
        srt: ctx.srt.then(|| at("srt")),
        cue: cue.then(|| at(CUE_EXT)),
    };
    Ok((paths, reserved))
}

fn write_file(
    job: &Job,
    plan: &FilePlan,
    tracker: &mut Tracker,
) -> Result<ExportedFile, ExportError> {
    let (paths, reserved) = output_paths(job.ctx, plan)?;
    let out = paths.audio.clone();
    let mut enc: Option<Encoding> = None;
    let mut chapters = Vec::new();
    let mut cues = Vec::new();
    let mut warnings = job.ctx.warnings.clone();
    for ch in &plan.chapters {
        job.check_cancel()?;
        tracker.emit(ExportPhase::Measuring);
        let (planned, levels) = job.prepare(ch)?;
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
            None => {
                let e = job.begin(&out, plan.kind)?;
                warnings.extend(low_bitrate_warning(
                    job.ctx.settings.loudness,
                    e.format(job.ctx.bitrate_kbps),
                ));
                enc.insert(e)
            }
        };
        let chapter_ms = planned.samples_to_ms(planned.plan.total_samples);
        let projected = e.writer.audio_bytes() + estimated_bytes(chapter_ms, job.ctx.bitrate_kbps);
        if projected > aw_export::MAX_AUDIO_BYTES {
            return Err(too_large(&plan.base_name, projected));
        }
        tracker.emit(ExportPhase::Encoding);
        let start_frame = e.project_frames;
        chapters.push(ExportedChapter {
            chapter_id: ch.chapter_id,
            title: ch.title.clone(),
            start_frame,
            start_ms: project_ms(start_frame),
        });
        if job.ctx.srt {
            cues.extend(job.cues(ch.chapter_id, &planned, start_frame));
        }
        warnings.extend(
            job.encode_chapter(&planned, levels, e)?
                .into_iter()
                .map(|w| format!("{}：{w}", ch.title)),
        );
        tracker.chapter_done += 1;
    }
    let enc = enc.ok_or_else(|| ExportError::Nothing {
        message: format!("「{}」里没有任何声音", plan.meta_title),
    })?;
    tracker.emit(ExportPhase::Writing);
    let file = finish_file(job, plan, enc, &paths, chapters, &cues, warnings)?;
    reserved.commit();
    Ok(file)
}

#[allow(clippy::too_many_arguments)]
fn finish_file(
    job: &Job,
    plan: &FilePlan,
    mut enc: Encoding,
    paths: &OutputPaths,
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
    let out = paths.audio.as_path();
    let srt_temp = paths
        .srt
        .as_ref()
        .map(|p| write_temp(p, &format_srt(cues)))
        .transpose()?;
    let marked = match plan.kind {
        FileKind::M4b => chapters.as_slice(),
        FileKind::M4a => &[],
    };
    let marks: Vec<Chapter> = marked
        .iter()
        .map(|c| Chapter {
            title: c.title.clone(),
            start_ms: c.start_ms,
        })
        .collect();
    let cue_temp = paths
        .cue
        .as_ref()
        .map(|p| write_temp(p, &format_cue(&marks)))
        .transpose()?;
    let frames: Vec<_> = marked
        .iter()
        .map(|c| {
            (
                c.title.as_str(),
                resampled_len(c.start_frame, PROJECT_RATE, enc.sample_rate),
            )
        })
        .collect();
    enc.writer
        .finish_frames(&frames, &file_meta(job.ctx, plan))?;
    // 音频写好以后再把字幕和 cue 表改名到位；任何一个失败就删掉已经到位的，不留半套文件
    let mut placed: Vec<&Path> = vec![out];
    for (temp, dest) in [(&srt_temp, &paths.srt), (&cue_temp, &paths.cue)] {
        if let (Some(temp), Some(dest)) = (temp, dest) {
            if let Err(e) = std::fs::rename(&temp.0, dest) {
                placed.iter().for_each(|p| {
                    let _ = std::fs::remove_file(p);
                });
                return Err(e.into());
            }
            placed.push(dest);
        }
    }
    let rate = u64::from(enc.sample_rate);
    Ok(ExportedFile {
        revision: job.ctx.revision,
        project_frames: enc.project_frames,
        output_frames: enc.pcm_samples,
        sample_rate: enc.sample_rate,
        path: out.to_string_lossy().into_owned(),
        kind: match plan.kind {
            FileKind::M4b => ExportFileKind::M4b,
            FileKind::M4a => ExportFileKind::M4a,
        },
        duration_ms: (enc.pcm_samples * 1000 + rate / 2) / rate,
        chapters,
        srt_path: paths.srt.as_ref().map(|p| p.to_string_lossy().into_owned()),
        cue_path: paths.cue.as_ref().map(|p| p.to_string_lossy().into_owned()),
        warnings,
    })
}

/// 写到 `<dest>.partial`，等音频文件写好再改名。
fn write_temp(dest: &Path, text: &str) -> Result<TempFile, ExportError> {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    let temp = TempFile(dest.with_file_name(name));
    std::fs::write(&temp.0, text)?;
    Ok(temp)
}

/// 一个输出文件的元数据：设置里的书名、作者、朗读者等，加上封面。
fn file_meta(ctx: &Context, plan: &FilePlan) -> M4bMeta {
    let m = &ctx.settings.metadata;
    M4bMeta {
        title: retitle(plan.kind, &plan.meta_title, &ctx.book_title, &m.title),
        author: m.author.clone(),
        narrator: m.narrator.clone(),
        year: m.year.clone(),
        genre: m.genre.clone(),
        description: m.description.clone(),
        cover: ctx.cover.clone(),
    }
}

/// `export_book` 的同步主体（在 blocking 线程上跑）。
pub(crate) fn export(
    project: &Project,
    opts: &ExportOptions,
    include_mix: bool,
    include_voice: bool,
    encoder: &dyn AacFrameEncoder,
    listener: &dyn ExportListener,
    cancel: &CancelToken,
) -> Result<Vec<ExportedFile>, ExportError> {
    if cancel.is_cancelled() {
        return Err(ExportError::cancelled());
    }
    let (ctx, _audio) = {
        let reader = project.open_reader()?;
        let _guard = reader.lock_cache_cleanup()?;
        let mut ctx =
            reader.read_export_snapshot(|revision| Context::load(&reader, revision, opts))?;
        ctx.check_ready()?;
        let audio = reader.freeze_export_audio(
            &mut ctx
                .inputs
                .values_mut()
                .flat_map(|input| &mut input.segments)
                .filter_map(|s| s.audio_path.as_mut())
                .take_while(|_| !cancel.is_cancelled()),
        )?;
        if cancel.is_cancelled() {
            return Err(ExportError::cancelled());
        }
        (ctx, audio)
    };
    let versions: &[Version] = if ctx.inputs.values().all(|i| i.mix.is_empty()) {
        &[Version::Original]
    } else if include_mix && include_voice {
        &[Version::Mix, Version::Voice]
    } else if include_voice {
        &[Version::Voice]
    } else {
        &[Version::Mix]
    };
    let mut tracker = Tracker {
        listener,
        file_index: 0,
        file_count: (ctx.files.len() * versions.len()) as u32,
        chapter_done: 0,
        chapter_total: ctx.chapter_total() * versions.len() as u32,
    };
    let mut done = Vec::new();
    for &version in versions {
        let job = Job {
            ctx: &ctx,
            encoder,
            cancel,
            version,
            accept_mix_issues: opts.accept_mix_issues,
        };
        if version == Version::Mix && !opts.accept_mix_issues {
            tracker.emit(ExportPhase::Measuring);
            job.check_mix()?;
        }
        for original in &ctx.files {
            job.check_cancel()?;
            let mut plan = original.clone();
            let suffix = match version {
                Version::Original => "",
                Version::Mix => " - 混音",
                Version::Voice => " - 纯人声",
            };
            plan.base_name.push_str(suffix);
            plan.meta_title.push_str(suffix);
            tracker.file_index = done.len() as u32;
            let file = write_file(&job, &plan, &mut tracker)
                .map_err(|e| job.explain_lost_sound(e, &plan, &done))?;
            listener.on_file_finished(file.clone());
            done.push(file);
        }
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

    /// 审查 M2：只给 M4B 换书名；每章一个的 M4A 标题是章名，不动；导入书名为空时也不动。
    #[test]
    fn retitle_only_touches_m4b_titles_starting_with_book_title() {
        assert_eq!(
            retitle(FileKind::M4b, "三体 · 卷一", "三体", "三体（典藏版）"),
            "三体（典藏版） · 卷一"
        );
        assert_eq!(
            retitle(FileKind::M4a, "三体问题", "三体", "三体（典藏版）"),
            "三体问题"
        );
        assert_eq!(retitle(FileKind::M4b, "合集", "", "新书名"), "合集");
        assert_eq!(retitle(FileKind::M4b, "三体", "三体", ""), "三体");
    }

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
            accept_mix_issues: false,
        };
        // 模拟界面正在用这条连接（翻页、查状态）
        let guard = project.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let p = Arc::clone(&project);
        std::thread::spawn(move || {
            let reader = p.open_reader().unwrap();
            let _ = tx.send(reader.read_export_snapshot(|rev| {
                Context::load(&reader, rev, &opts).map(|c| c.inputs.len())
            }));
        });
        let loaded = rx.recv_timeout(Duration::from_secs(5));
        drop(guard);
        let n = loaded.expect("导出加载在等界面共用的项目锁").unwrap();
        assert_eq!(n, 2);
    }
}
