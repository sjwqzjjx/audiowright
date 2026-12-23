// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出：M4B（整本 / 每卷）、M4A（每章）和 SRT。

mod api;
mod layout;
mod mastering;
mod mixed;
mod naming;
mod run;
mod settings;
mod srt;

pub(crate) use mixed::MixedMaster;

pub use api::{
    AacEncoderSetup, AacFrameEncoder, EncoderError, ExportError, ExportFileKind, ExportListener,
    ExportOptions, ExportPhase, ExportProgress, ExportedChapter, ExportedFile, UnreadySegment,
    export_book,
};
pub use settings::{
    ExportChannels, ExportCoverChoice, ExportMetadata, ExportSampleRate, ExportSettings,
    LoudnessPreset,
};

/// 怎么拆分输出文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportSplit {
    /// 每卷一个 M4B（没有卷的章合成一个以书名命名的文件）。
    PerVolume,
    /// 整本一个 M4B。
    WholeBook,
    /// 每章一个 M4A（不带章节）。
    PerChapter,
}
