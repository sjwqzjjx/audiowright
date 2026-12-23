// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出的 FFI 类型：外部 AAC 编码器、选项、进度、错误、结果，以及 `export_book`。

use std::sync::Arc;

use crate::audio_errors::AudioError;
use crate::mix::MixIssue;
use crate::project::Project;
use crate::render::CancelToken;

use super::ExportSplit;
use super::layout::LayoutError;

/// 编码器 `begin` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AacEncoderSetup {
    /// 2 字节 AudioSpecificConfig（写进 esds）。
    pub audio_specific_config: Vec<u8>,
    /// 编码器在输出开头插的前导样本数（AudioToolbox 的 AAC-LC 是 2112）。
    pub priming_samples: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum EncoderError {
    #[error("{message}")]
    Failed { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for EncoderError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { message: e.reason }
    }
}

/// AAC-LC 编码器（Swift 用 AudioToolbox 实现）。导出时每个输出文件调用一次 `begin`，
/// 然后多次 `encode`，最后 `finish`。帧是不带 ADTS 头的原始 AAC，每帧 1024 个样本。
/// 在导出的后台线程上同步调用；同一时间只有一个导出在用它。
#[uniffi::export(with_foreign)]
pub trait AacFrameEncoder: Send + Sync {
    /// 开始一个新文件（丢弃之前的状态）。
    fn begin(
        &self,
        sample_rate: u32,
        channels: u32,
        bitrate_kbps: u32,
    ) -> Result<AacEncoderSetup, EncoderError>;
    /// 喂一块 PCM（按 begin 的声道数交错，f32 小端），返回已经产出的帧（可能为空）。
    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError>;
    /// 输入结束，冲出剩余帧。
    fn finish(&self) -> Result<Vec<Vec<u8>>, EncoderError>;
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExportOptions {
    pub split: ExportSplit,
    /// 只导出这些卷里的章（对三种拆分都生效）；nil 表示全书。
    pub volume_ids: Option<Vec<i64>>,
    /// 输出目录（必须已存在）。
    pub out_dir: String,
    /// AAC 码率，0 时用 64。
    pub bitrate_kbps: u32,
    /// 同时给每个输出文件写一个同名 SRT 字幕。
    pub srt: bool,
    /// 音轨有问题（素材缺失、无处可放）时照样导出，缺的那几轨静音并写进警告。
    /// 为 false 时先逐章核对，有问题就一个文件都不写，报 `MixIssues`，由用户看过清单再决定；
    /// 核对之后素材才丢的，停在那个文件，同样报 `MixIssues`，已写好的文件保留。
    #[uniffi(default = false)]
    pub accept_mix_issues: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportPhase {
    /// 读一章、做计划、测整章响度。
    Measuring,
    /// 拼接并编码一章。
    Encoding,
    /// 编码完一个文件，写 moov、拷音频数据、改名。
    Writing,
}

/// 进度：`file_index` 从 0 起；`chapter_done` 是全部文件里已完成的章数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ExportProgress {
    pub file_index: u32,
    pub file_count: u32,
    pub chapter_done: u32,
    pub chapter_total: u32,
    pub phase: ExportPhase,
}

/// 导出进度回调。在导出的后台线程上调用，必须立即返回（更新界面请自己派发到 MainActor）；
/// 可以在里面调用 `CancelToken::cancel()`。
#[uniffi::export(with_foreign)]
pub trait ExportListener: Send + Sync {
    fn on_progress(&self, progress: ExportProgress);
    /// 一个文件已经写好（改名到最终路径）。多文件导出中途取消或出错时，已写好的文件会保留，
    /// 调用方据此知道是哪几个（`export_book` 的错误里不带这个列表）。
    fn on_file_finished(&self, file: ExportedFile);
}

/// 一句没就绪的句子（报错时列出）。`segment_index` 是章内句序，从 1 起。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnreadySegment {
    pub chapter_id: i64,
    pub chapter_title: String,
    pub segment_index: u32,
    pub segment_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ExportError {
    /// 有句子没就绪（未渲染、失败或缓存丢失）。`segments` 最多前 10 句，`total` 是总数。
    #[error("{message}")]
    NotReady {
        message: String,
        segments: Vec<UnreadySegment>,
        total: u32,
    },
    /// 有音轨放不进成品。文案说明还没写文件，或途中停下时已完成哪几章。用户同意后带 `accept_mix_issues` 重新导出。
    #[error("{message}")]
    MixIssues {
        message: String,
        issues: Vec<MixIssue>,
    },
    /// 一个 M4B 超过 255 章，文案里有拆分建议。
    #[error("{message}")]
    TooManyChapters { message: String },
    /// 没有要导出的章。
    #[error("{message}")]
    Nothing { message: String },
    /// 一个文件会超过 4 GB（M4B 的上限），文案里有拆分或降低码率的建议。编码前能预估到时
    /// 一个文件都不写就报。
    #[error("{message}")]
    TooLarge { message: String },
    #[error("{message}")]
    Encoder { message: String },
    /// 读缓存音频或拼接出错；和某一句有关时带上句子 id。
    #[error("{message}")]
    Audio {
        message: String,
        segment_id: Option<i64>,
    },
    #[error("{message}")]
    Io { message: String },
    #[error("{message}")]
    Cancelled { message: String },
    #[error("{message}")]
    Invalid { message: String },
    #[error("{message}")]
    Project { message: String },
}

/// 文件太大时的建议。
pub(crate) const TOO_LARGE_HINT: &str = "；请改用每卷一个文件或每章一个文件，或者降低码率";

impl ExportError {
    pub(crate) fn cancelled() -> Self {
        Self::Cancelled {
            message: "导出已取消".into(),
        }
    }
}

impl From<EncoderError> for ExportError {
    fn from(e: EncoderError) -> Self {
        Self::Encoder {
            message: format!("AAC 编码失败：{e}"),
        }
    }
}

impl From<LayoutError> for ExportError {
    fn from(e: LayoutError) -> Self {
        match e {
            LayoutError::Nothing(message) => Self::Nothing { message },
            LayoutError::TooManyChapters(message) => Self::TooManyChapters { message },
        }
    }
}

impl From<aw_dsp::DspError> for ExportError {
    fn from(e: aw_dsp::DspError) -> Self {
        match e {
            aw_dsp::DspError::Cancelled => Self::cancelled(),
            other => AudioError::from(other).into(),
        }
    }
}

impl From<AudioError> for ExportError {
    fn from(e: AudioError) -> Self {
        match e {
            AudioError::Project { message } => Self::Project { message },
            AudioError::Audio {
                message,
                segment_id,
            } => Self::Audio {
                message,
                segment_id,
            },
            AudioError::Invalid { message } => Self::Invalid { message },
        }
    }
}

impl From<aw_project::ProjectError> for ExportError {
    fn from(e: aw_project::ProjectError) -> Self {
        AudioError::from(e).into()
    }
}

impl From<crate::errors::ProjectError> for ExportError {
    fn from(e: crate::errors::ProjectError) -> Self {
        AudioError::from(e).into()
    }
}

impl From<aw_export::ExportError> for ExportError {
    fn from(e: aw_export::ExportError) -> Self {
        let message = e.to_string();
        match e {
            aw_export::ExportError::TooManyChapters { .. } => Self::TooManyChapters { message },
            aw_export::ExportError::TooLarge => Self::TooLarge {
                message: format!("{message}{TOO_LARGE_HINT}"),
            },
            aw_export::ExportError::Io(io) => Self::from(io),
            _ => Self::Invalid { message },
        }
    }
}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io {
            message: format!("写文件失败：{}", aw_text::sys_error::io_message(&e)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportFileKind {
    M4b,
    M4a,
}

/// 文件里的一章（M4A 只有一条，起点 0，但不写进文件）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExportedChapter {
    pub chapter_id: i64,
    pub title: String,
    /// 文件内起点，单位为 48 kHz 工程帧。
    pub start_frame: u64,
    pub start_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExportedFile {
    /// 冻结输入时的项目修订。
    pub revision: i64,
    /// 48 kHz 工程总帧数。
    pub project_frames: u64,
    /// 输出采样率及有效 PCM 帧数，不含 AAC 前导和尾部补齐，立体声不翻倍。
    pub sample_rate: u32,
    pub output_frames: u64,
    pub path: String,
    pub kind: ExportFileKind,
    /// 有效音频时长（去掉 AAC 前导和尾部补齐）。
    pub duration_ms: u64,
    pub chapters: Vec<ExportedChapter>,
    pub srt_path: Option<String>,
    /// 章节表 `<名>.cue.txt`（每行 `HH:MM:SS<TAB>章名`，与 M4B 章节一致）；每章一个文件时为 nil。
    pub cue_path: Option<String>,
    /// 非致命的问题（空句、异常样本、封面读不出、ACX 要求没达到等）。
    pub warnings: Vec<String>,
}

/// future 被丢弃（调用方的任务被取消）时触发取消令牌；正常完成后解除。
struct CancelOnDrop(Option<Arc<CancelToken>>);

impl CancelOnDrop {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(c) = &self.0 {
            c.cancel();
        }
    }
}

/// 导出整本 / 每卷 / 每章。在后台线程上跑，不阻塞调用方；取消用 `cancel`（在块之间生效，
/// 删除正在写的文件，已写完的文件保留并已逐个通过 `ExportListener::on_file_finished` 告知）。
/// 只导出朗读的章；有句子没就绪时一个文件都不写，报 `NotReady`。
///
/// 每个输出文件开始写之前先用空的占位文件原子地占住文件名，同时进行的另一个导出或同名新文件
/// 会让本次改用“ (2)”等序号，不会互相覆盖；失败或取消时删掉占位。
///
/// 取消：UniFFI 不会把 Swift 的 Task 取消传到 Rust，Swift 请用 AWCore 的
/// `exportBookCancellable`（它在 `withTaskCancellationHandler` 里调 `cancel.cancel()`），
/// 或自己这样包一层。Rust 调用方丢弃这个 future 时也会自动触发 `cancel`。
#[uniffi::export(async_runtime = "tokio")]
pub async fn export_book(
    project: Arc<Project>,
    options: ExportOptions,
    encoder: Arc<dyn AacFrameEncoder>,
    listener: Arc<dyn ExportListener>,
    cancel: Arc<CancelToken>,
) -> Result<Vec<ExportedFile>, ExportError> {
    project
        .export_versions(options, true, false, encoder, listener, cancel)
        .await
}

#[uniffi::export(async_runtime = "tokio")]
impl Project {
    /// 两版共享一次工程快照、同一时间轴，分别测量并编码。无活动音轨时只写一份。
    pub async fn export_versions(
        self: Arc<Self>,
        options: ExportOptions,
        include_mix: bool,
        include_voice: bool,
        encoder: Arc<dyn AacFrameEncoder>,
        listener: Arc<dyn ExportListener>,
        cancel: Arc<CancelToken>,
    ) -> Result<Vec<ExportedFile>, ExportError> {
        if !include_mix && !include_voice {
            return Err(ExportError::Invalid {
                message: "请至少选择一种导出版本".into(),
            });
        }
        let guard = CancelOnDrop(Some(cancel.clone()));
        let task = tokio::task::spawn_blocking(move || {
            super::run::export(
                &self,
                &options,
                include_mix,
                include_voice,
                encoder.as_ref(),
                listener.as_ref(),
                &cancel,
            )
        });
        let result = task.await.map_err(|e| ExportError::Invalid {
            message: format!("内部错误：{e}"),
        });
        guard.disarm();
        result?
    }
}
