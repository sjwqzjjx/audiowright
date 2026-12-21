// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出流程：读元数据 → 分文件 → 检查就绪 → 逐文件逐章拼接、编码、写 M4B / M4A / SRT。
//!
//! 每章用和播放相同的计划与 `MasteredStream`；每 1 秒一块交给编码器。章节起点按已喂给
//! 编码器的 PCM 样本数换算（M4bWriter 写 elst 跳过 AAC 前导，展示时间轴就是 PCM 时间轴）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aw_dsp::{ConvertedStream, MasteredStream, OutputMeter, resampled_len};
use aw_export::{Chapter, FileKind, Gapless, M4bMeta, M4bWriter, format_cue};
use aw_project::SegmentKind;

use super::api::{
    AacFrameEncoder, ExportError, ExportFileKind, ExportListener, ExportOptions, ExportPhase,
    ExportProgress, ExportedChapter, ExportedFile, TOO_LARGE_HINT, UnreadySegment,
};
use super::layout::{FileChapter, FilePlan, plan_files};
use super::naming::{Reserved, reserve_base};
use super::settings::{self, ExportSettings, LoudnessPreset};
use super::srt::{Cue, format_srt};
use crate::assemble::{ChapterInput, Planned, load_chapter, planned_chapter};
use crate::project::Project;
use crate::render::CancelToken;

/// 未就绪报错时最多列出几句。
const UNREADY_LIST_LIMIT: usize = 10;
/// 按码率预估文件大小时留的余量（AAC 实际码率会略有波动，另有容器开销）。
const SIZE_MARGIN: f64 = 1.05;

/// 输出格式：采样率、声道数、AAC 码率。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OutputFormat {
    sample_rate: u32,
    channels: u32,
    bitrate_kbps: u32,
}

/// 有损编码会把峰值抬高，母带时给 ACX / 播客的峰值上限再压低多少（dB）：按“每 kHz 采样率分到多少码率”
/// （kbps ÷ kHz）分档，每项是（该档上限，余量），从小到大取第一个不超过上限的档。
/// 低码率时编码器对噪声类内容（擦音）只保留能量、不保留波形，重建出的峰值和限幅前的波形无关，
/// 只能留经验余量。同样 64 kbps，48 kHz 比 24 kHz 差得多；立体声是双单声道，编码器按和差编码，
/// 几乎不额外占码率，所以不按声道分摊。
/// 界面开放的码率落在 1.33、2.0、2.67、2.90、3.33、3.63、4.0、4.35、5.33、5.80 这些点上；
/// 档的边界取在相邻实测点的中间（1.65、2.8、4.8），离每个实测点都有余地。
/// App 测试（AudioToolbox AAC-LC、尖峰和擦音很多的内容）实测编码后峰值比限幅上限最多高：
/// 1.33 约 3.0 dB，2.0 约 1.9 dB，2.67 约 0.9～1.7 dB，2.9～4.35 约 0.9 dB，5.3 以上约 0；余量再多留约 0.4 dB。
/// 注意：码率很低时编码后的峰值主要由信号能量和编码噪声决定，再压低上限几乎没用（实测 48 kHz 立体声
/// 64 kbps 的播客，上限从 -2 降到 -4.5 dBTP，编码后真峰值都是 -2.1），所以 44.1 / 48 kHz 下
/// ACX / 播客只开放 ≥ [`MIN_STRICT_BITRATE_ABOVE_NATIVE`] 的码率（见 [`min_strict_bitrate`]）。
const CODEC_HEADROOM: [(f64, f64); 4] = [(1.65, 3.5), (2.8, 2.5), (4.8, 1.3), (f64::INFINITY, 0.8)];

/// ACX / 播客的最低码率（kbps），更低时界面不开放，接口照常导出但给警告：
/// 44.1 / 48 kHz 下低于 128 kbps 时编码后的峰值压不住；24 kHz 立体声低于 64 kbps（每声道 24 kbps）时
/// 编码后响度掉约 1.5 LU（实测 48 kbps 播客 -16.0 → -17.5 LUFS）。24 kHz 单声道不限。
const MIN_STRICT_BITRATE_ABOVE_NATIVE: u32 = 128;
const MIN_STRICT_BITRATE_NATIVE_STEREO: u32 = 64;

fn min_strict_bitrate(fmt: OutputFormat, src_rate: u32) -> u32 {
    if fmt.sample_rate > src_rate {
        MIN_STRICT_BITRATE_ABOVE_NATIVE
    } else if fmt.channels > 1 {
        MIN_STRICT_BITRATE_NATIVE_STEREO
    } else {
        0
    }
}

fn codec_headroom_db(fmt: OutputFormat) -> f64 {
    let per_khz = f64::from(fmt.bitrate_kbps) * 1000.0 / f64::from(fmt.sample_rate.max(1));
    CODEC_HEADROOM
        .iter()
        .find(|(upper, _)| per_khz <= *upper)
        .map_or(0.0, |&(_, db)| db)
}

/// 导出用的母带规格：标准预设保持 M1 原样（不加余量）；ACX / 播客按真峰值限幅，并按码率留编码余量。
/// 立体声（左右相同的双单声道）只有播客把 LUFS 目标降 10·log10(2) ≈ 3.01 dB：平台按文件测量
/// （BS.1770 把各声道功率相加，AES TD1004 的 -16 LUFS 指立体声文件），不补偿的话立体声文件会响 3 LU。
/// 标准是本程序自己的口径，立体声不补偿，每声道与单声道、App 内试听一样响；ACX 按各声道 RMS 计，不补偿。
/// ACX 的要求虽是采样峰值，但编码会把样点间的峰值重建到样点上（实测 64 kbps 时编码后采样峰值
/// 比编码前高 1 dB，接近编码前的真峰值），只限采样峰值压不住，所以导出时也按真峰值限。
/// 重采样路径（44.1 / 48 kHz）上所有预设都按真峰值限幅（见 `aw_dsp::ConvertedStream`）。
fn master_spec(preset: LoudnessPreset, fmt: OutputFormat) -> aw_dsp::MasterSpec {
    let base = preset.dsp().spec();
    match preset {
        LoudnessPreset::Standard => base,
        LoudnessPreset::Acx | LoudnessPreset::Podcast => {
            let dual_mono_db = if preset == LoudnessPreset::Podcast {
                10.0 * f64::from(fmt.channels.max(1)).log10()
            } else {
                0.0
            };
            aw_dsp::MasterSpec {
                target_db: base.target_db - dual_mono_db,
                true_peak: true,
                ..base
            }
            .with_headroom(codec_headroom_db(fmt))
        }
    }
}

/// ACX / 播客用了过低的码率时的警告（界面不会给这样的组合，只有直接调接口才会碰到）。
fn low_bitrate_warning(preset: LoudnessPreset, fmt: OutputFormat, src_rate: u32) -> Option<String> {
    let min = min_strict_bitrate(fmt, src_rate);
    let name = match preset {
        LoudnessPreset::Standard => return None,
        LoudnessPreset::Acx => "ACX",
        LoudnessPreset::Podcast => "播客",
    };
    (fmt.bitrate_kbps < min).then(|| {
        format!(
            "码率 {} kbps 低于 {min} kbps：{} Hz {} 声道下编码后的峰值或响度可能达不到{name}的要求，建议改用 {min} kbps 或更高",
            fmt.bitrate_kbps, fmt.sample_rate, fmt.channels
        )
    })
}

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
        let stored = settings::load(&reader)?;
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
            inputs.insert(c.chapter_id, load_chapter(&reader, c.chapter_id)?);
        }
        let project_dir = reader.path().to_path_buf();
        let mut warnings = Vec::new();
        let cover_path = settings::cover_file(&stored, &project_dir, stored.settings.cover);
        let cover = read_cover(cover_path, &mut warnings);
        Ok(Self {
            reader,
            project_dir,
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
    /// 章音频的采样率（母带测量、增益、章节与字幕时间都按它算）。
    src_rate: u32,
    /// 已编码的章样本数（章采样率）。
    src_samples: u64,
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
    Direct(Box<MasteredStream<'static, aw_dsp::WavSource>>),
    Converted(Box<ConvertedStream<'static, aw_dsp::WavSource>>),
}

impl ChapterStream {
    fn next_block(&mut self, max: usize) -> Result<Option<Vec<f32>>, aw_dsp::DspError> {
        match self {
            Self::Direct(s) => s.next_block(max),
            Self::Converted(s) => s.next_block(max),
        }
    }
}

/// 单声道样本按声道数复制成交错的小端 f32 字节（立体声是左右相同的双单声道）。
fn interleaved_le(block: &[f32], channels: u32) -> Vec<u8> {
    block
        .iter()
        .flat_map(|v| std::iter::repeat_n(v.to_le_bytes(), channels as usize))
        .flatten()
        .collect()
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

    fn begin(&self, out: &Path, kind: FileKind, src_rate: u32) -> Result<Encoding, ExportError> {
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
        Ok(Encoding {
            writer: M4bWriter::create_with_kind(out, sample_rate, asc, kind)?,
            priming: setup.priming_samples,
            src_rate,
            src_samples: 0,
            sample_rate,
            channels,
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

    /// 按响度预设拼接一章并交给编码器，累加喂入的样本数；返回没达到预设要求的项（中文）。
    fn encode_chapter(
        &self,
        planned: &Planned,
        enc: &mut Encoding,
    ) -> Result<Vec<String>, ExportError> {
        let levels = planned.levels(&|| self.cancel.is_cancelled())?;
        let preset = self.ctx.settings.loudness.dsp();
        let spec = master_spec(
            self.ctx.settings.loudness,
            enc.format(self.ctx.bitrate_kbps),
        );
        let mastered = MasteredStream::owned_with_spec(
            planned.plan.clone(),
            planned.segments.clone(),
            levels,
            spec,
        );
        let src_end = enc.src_samples + planned.plan.total_samples;
        let mut stream = if enc.sample_rate == enc.src_rate {
            ChapterStream::Direct(Box::new(mastered))
        } else {
            // 输出长度按整个文件累计取整，章与章之间不积累误差
            let out_end = resampled_len(src_end, enc.src_rate, enc.sample_rate);
            ChapterStream::Converted(Box::new(ConvertedStream::new(
                mastered.without_limiter(),
                enc.sample_rate,
                out_end - enc.pcm_samples,
                spec,
            )?))
        };
        let mut meter = (self.ctx.settings.loudness != LoudnessPreset::Standard)
            .then(|| OutputMeter::new(enc.sample_rate));
        while let Some(block) = stream.next_block(enc.sample_rate as usize)? {
            self.check_cancel()?;
            if let Some(m) = meter.as_mut() {
                m.feed(&block);
            }
            enc.pcm_samples += block.len() as u64;
            let bytes = interleaved_le(&block, enc.channels);
            enc.writer.push_frames(&self.encoder.encode(bytes)?)?;
        }
        enc.src_samples = src_end;
        Ok(meter.map_or_else(Vec::new, |m| preset.check(&m.stats())))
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
            None => {
                let e = job.begin(&out, plan.kind, planned.sample_rate())?;
                warnings.extend(low_bitrate_warning(
                    job.ctx.settings.loudness,
                    e.format(job.ctx.bitrate_kbps),
                    e.src_rate,
                ));
                enc.insert(e)
            }
        };
        if e.src_rate != planned.sample_rate() {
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
        // 章节与字幕时间按章采样率算：换输出采样率不改变它们
        let start_ms = e.src_samples * 1000 / u64::from(e.src_rate);
        chapters.push(ExportedChapter {
            chapter_id: ch.chapter_id,
            title: ch.title.clone(),
            start_ms,
        });
        if job.ctx.srt {
            cues.extend(job.cues(ch.chapter_id, &planned, start_ms)?);
        }
        warnings.extend(
            job.encode_chapter(&planned, e)?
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
    let cue_temp = paths
        .cue
        .as_ref()
        .map(|p| write_temp(p, &format_cue(&marks)))
        .transpose()?;
    enc.writer.finish(&marks, &file_meta(job.ctx, plan))?;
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

    fn fmt(rate: u32, ch: u32, kbps: u32) -> OutputFormat {
        OutputFormat {
            sample_rate: rate,
            channels: ch,
            bitrate_kbps: kbps,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// 审查 I2：编码余量按码率给，标准预设不加（保持 M1 逐位不变）。
    #[test]
    fn master_spec_adds_codec_headroom_by_bitrate() {
        let ceiling = |p, rate, kbps| master_spec(p, fmt(rate, 1, kbps)).ceiling_db;
        assert_eq!(ceiling(LoudnessPreset::Standard, 24_000, 48), -3.0);
        assert_eq!(
            master_spec(LoudnessPreset::Standard, fmt(24_000, 1, 64)),
            aw_dsp::LoudnessPreset::Standard.spec()
        );
        // 余量按“每 kHz 采样率的码率”分档：同样 64 kbps，48 kHz 比 24 kHz 留得多
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 48), -5.5)); // 2.0
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 64), -5.5)); // 2.67
        assert!(near(ceiling(LoudnessPreset::Acx, 24_000, 128), -3.8)); // 5.33
        assert!(near(ceiling(LoudnessPreset::Podcast, 24_000, 64), -3.5));
        assert!(near(ceiling(LoudnessPreset::Podcast, 24_000, 32), -4.5)); // 1.33
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 64), -6.5)); // 1.33
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 96), -5.5)); // 2.0
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 128), -5.5)); // 2.67
        assert!(near(ceiling(LoudnessPreset::Acx, 44_100, 128), -4.3)); // 2.90
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 192), -4.3)); // 4.0
        assert!(near(ceiling(LoudnessPreset::Acx, 44_100, 192), -4.3)); // 4.35
        assert!(near(ceiling(LoudnessPreset::Acx, 48_000, 256), -3.8)); // 5.33
        // 编码会把样点间峰值“搬”到样点上，ACX 只限采样峰值压不住，导出时也按真峰值限
        assert!(master_spec(LoudnessPreset::Acx, fmt(24_000, 1, 64)).true_peak);
        assert!(master_spec(LoudnessPreset::Podcast, fmt(24_000, 1, 64)).true_peak);
        assert!(!master_spec(LoudnessPreset::Standard, fmt(24_000, 1, 64)).true_peak);
    }

    /// 复审 M1：余量表的每个边界含在本档里，刚过边界落到下一档；表从小到大排列、余量递减。
    #[test]
    fn codec_headroom_table_boundaries() {
        // per_khz = kbps × 1000 / 采样率；采样率取 1000 时 per_khz 就是 kbps，方便逐点核对
        let at = |kbps: u32| codec_headroom_db(fmt(1_000, 1, kbps));
        assert!(
            CODEC_HEADROOM
                .windows(2)
                .all(|w| w[0].0 < w[1].0 && w[0].1 > w[1].1)
        );
        for (i, &(upper, db)) in CODEC_HEADROOM.iter().enumerate() {
            if !upper.is_finite() {
                continue;
            }
            let rate = 1_000_000;
            let kbps = (upper * 1000.0).round() as u32; // per_khz 正好是边界
            assert!(
                near(codec_headroom_db(fmt(rate, 1, kbps)), db),
                "边界 {upper}"
            );
            let next = CODEC_HEADROOM[i + 1].1;
            assert!(
                near(codec_headroom_db(fmt(rate, 1, kbps + 1)), next),
                "过边界 {upper}"
            );
        }
        assert!(near(at(1), 3.5));
        assert!(near(at(1_000), 0.8));
        // 界面开放的码率点离边界都至少 0.1 kbps/kHz
        for kbps in [32u32, 48, 64, 96, 128, 160, 192, 256] {
            for rate in [24_000u32, 44_100, 48_000] {
                let r = f64::from(kbps) * 1000.0 / f64::from(rate);
                let gap = CODEC_HEADROOM
                    .iter()
                    .map(|(u, _)| (u - r).abs())
                    .fold(f64::INFINITY, f64::min);
                assert!(gap >= 0.1, "{kbps} kbps @ {rate} Hz（{r:.2}）离边界太近");
            }
        }
    }

    /// 复审 I1（方案 a）：立体声只有播客降 3.01 dB；标准、ACX 不变。
    #[test]
    fn only_podcast_compensates_stereo_loudness() {
        let target = |p, ch| master_spec(p, fmt(24_000, ch, 64)).target_db;
        let dual = 10.0 * 2f64.log10();
        assert!(near(target(LoudnessPreset::Podcast, 2), -16.0 - dual));
        assert!(near(target(LoudnessPreset::Podcast, 1), -16.0));
        assert_eq!(target(LoudnessPreset::Standard, 2), -18.0);
        assert_eq!(
            target(LoudnessPreset::Acx, 2),
            target(LoudnessPreset::Acx, 1)
        );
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
