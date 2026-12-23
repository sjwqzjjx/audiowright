// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 章节拼接 DSP：去首尾静音、句级响度、停顿、淡入淡出、两遍章节母带。
//!
//! 全部流式：任何时刻内存里只有一句的样本和一个输出块，不随章长增长。

mod convert;
mod held;
mod limiter;
mod loudness;
mod master;
mod out_meter;
mod pause;
mod plan;
mod preset;
mod render;
mod resample;
mod sinc_resample;
mod source;
mod trim;
mod truepeak;

pub use convert::ConvertedStream;
pub use limiter::{LIMITER_CEILING_DBFS, LIMITER_LOOKAHEAD_MS, Limiter, StereoLimiter};
pub use loudness::{
    BusMeter, MIN_MEASURE_MS, SEGMENT_GAIN_LIMIT_DB, SEGMENT_TARGET_LUFS, measure_lufs,
    median_gain_db, segment_gain_db,
};
pub use master::{
    CHAPTER_GAIN_LIMIT_DB, CHAPTER_TARGET_LUFS, MasteredStream, chapter_gain_db, master_chapter,
};
pub use out_meter::{NOISE_WINDOW_MS, OutputMeter, OutputStats};
pub use pause::{PauseRules, SegmentKind};
pub use plan::{
    Analyzer, AudioPlan, ChannelLayout, ChapterPlan, DEFAULT_SAMPLE_RATE, EMPTY_SEGMENT_MS,
    PROJECT_RATE, PlanItem, Segment, SegmentAnalysis, TimelineEntry, TrackRef, analyze_segment,
    chapter_rate, plan_chapter, plan_chapter_at_rate_with, plan_chapter_with, power_db,
};
pub use preset::{
    ACX_NOISE_FLOOR_MAX_DB, ACX_PEAK_DBFS, ACX_RMS_MAX_DB, ACX_RMS_MIN_DB, ACX_TARGET_RMS_DB,
    ChapterLevels, LevelMeasure, LoudnessPreset, MasterSpec, PODCAST_TARGET_LUFS,
    PODCAST_TRUE_PEAK_DBTP,
};
pub use render::{
    ChapterMeter, FADE_MS, PreMasterStream, measure_chapter, measure_chapter_cancellable,
    measure_chapter_levels, measure_chapter_levels_cancellable,
};
pub use resample::resample_linear;
pub use sinc_resample::{SincResampler, resampled_len};
pub use source::{
    MemorySource, SAMPLE_CLAMP, SampleReader, SegmentAudio, SegmentSource, WavSource,
    decoded_samples, read_all,
};
pub use trim::{TRIM_MARGIN_MS, TRIM_THRESHOLD_DBFS, TRIM_WINDOW_MS, trim_range};
pub use truepeak::TruePeakEstimator;

#[derive(Debug, thiserror::Error)]
pub enum DspError {
    #[error("读音频失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("WAV 文件无法解析：{0}")]
    Wav(String),
    #[error("不支持的 WAV 格式：{channels} 声道，{bits} 位")]
    UnsupportedWav { channels: u16, bits: u16 },
    #[error("采样率无效：{0}")]
    InvalidSampleRate(u32),
    #[error("响度测量失败：{0}")]
    Loudness(String),
    #[error("重采样失败：{0}")]
    Resample(String),
    #[error("第 {segment_id} 句的音频在两遍之间变了")]
    SourceChanged { segment_id: i64 },
    #[error("已取消")]
    Cancelled,
    #[error("有 {total} 句还没有就绪（前几句：{ids:?}）")]
    NotReady { ids: Vec<i64>, total: usize },
    /// 读某一句的缓存音频出错：带上句子 id，调用方可以定位并重渲染那一句。
    #[error("第 {segment_id} 句：{source}")]
    Segment {
        segment_id: i64,
        #[source]
        source: Box<DspError>,
    },
}

impl DspError {
    /// 出错的句子 id（错误和某一句相关时）。
    pub fn segment_id(&self) -> Option<i64> {
        match self {
            Self::Segment { segment_id, .. } | Self::SourceChanged { segment_id } => {
                Some(*segment_id)
            }
            _ => None,
        }
    }

    /// 给读某句时的错误包上句子 id；已经带 id 或者涉及多句的错误原样返回。
    pub(crate) fn in_segment(self, segment_id: i64) -> Self {
        match self {
            Self::Segment { .. }
            | Self::SourceChanged { .. }
            | Self::NotReady { .. }
            | Self::Cancelled => self,
            other => Self::Segment {
                segment_id,
                source: Box::new(other),
            },
        }
    }
}
