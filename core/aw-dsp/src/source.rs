// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 句子的样本来源：渲染缓存里的 WAV，或测试用的内存样本。

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;

use crate::DspError;

/// 按块读出单声道 f32 样本（-1.0..=1.0）。
pub trait SampleReader {
    fn sample_rate(&self) -> u32;
    /// 读到 `out` 里，返回实际读到的样本数；0 表示读完。
    fn read(&mut self, out: &mut [f32]) -> Result<usize, DspError>;
}

/// 一句的样本来源。每次 `open` 都从头读。
pub trait SegmentSource {
    fn open(&self) -> Result<Box<dyn SampleReader + '_>, DspError>;
}

/// 样本绝对值上限：超过的夹到这里（留余量给后面的句增益、章增益和限幅器）。
pub const SAMPLE_CLAMP: f32 = 4.0;

/// 读出来的一整句。
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
    /// 被修正的样本数：NaN / 无穷大改成 0，绝对值超过 [`SAMPLE_CLAMP`] 的夹住。
    pub repaired: usize,
    /// 清洗后样本内容的指纹（FNV-1a 64，连同采样率），用来发现两遍之间音频变了。
    pub fingerprint: u64,
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

/// 清洗一块样本，返回修正了几个。
fn sanitize(block: &mut [f32]) -> usize {
    block.iter_mut().fold(0, |count, v| {
        if !v.is_finite() {
            *v = 0.0;
            count + 1
        } else if v.abs() > SAMPLE_CLAMP {
            *v = v.clamp(-SAMPLE_CLAMP, SAMPLE_CLAMP);
            count + 1
        } else {
            count
        }
    })
}

/// 读出整句样本（一句最长几十秒，几 MB，可以整句放内存）。
/// 推理偶尔溢出产生的 NaN / Inf 在这里统一清洗，后面的响度和限幅都只见有限值。
pub fn read_all(src: &dyn SegmentSource) -> Result<SegmentAudio, DspError> {
    let mut reader = src.open()?;
    let sample_rate = reader.sample_rate();
    if sample_rate == 0 {
        return Err(DspError::InvalidSampleRate(sample_rate));
    }
    let mut samples = Vec::new();
    let mut repaired = 0;
    let mut fingerprint = fnv1a(FNV_OFFSET, &sample_rate.to_le_bytes());
    let mut buf = vec![0.0f32; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(SegmentAudio {
                sample_rate,
                samples,
                repaired,
                fingerprint,
            });
        }
        repaired += sanitize(&mut buf[..n]);
        fingerprint = buf[..n]
            .iter()
            .fold(fingerprint, |h, v| fnv1a(h, &v.to_bits().to_le_bytes()));
        samples.extend_from_slice(&buf[..n]);
    }
}

/// 内存里的样本（测试和合成用）。
#[derive(Debug, Clone)]
pub struct MemorySource {
    pub sample_rate: u32,
    pub samples: Arc<[f32]>,
}

impl MemorySource {
    pub fn new(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self {
            sample_rate,
            samples: samples.into(),
        }
    }
}

struct MemoryReader<'a> {
    rate: u32,
    rest: &'a [f32],
}

impl SampleReader for MemoryReader<'_> {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, DspError> {
        let n = out.len().min(self.rest.len());
        out[..n].copy_from_slice(&self.rest[..n]);
        self.rest = &self.rest[n..];
        Ok(n)
    }
}

impl SegmentSource for MemorySource {
    fn open(&self) -> Result<Box<dyn SampleReader + '_>, DspError> {
        Ok(Box::new(MemoryReader {
            rate: self.sample_rate,
            rest: &self.samples,
        }))
    }
}

/// 渲染缓存里的 WAV：单声道，16 位整数或 32 位浮点。
#[derive(Debug, Clone)]
pub struct WavSource {
    pub path: PathBuf,
}

impl WavSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

enum WavSamples {
    Int16(hound::WavIntoSamples<BufReader<File>, i16>),
    Float(hound::WavIntoSamples<BufReader<File>, f32>),
}

thread_local! {
    static DECODED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// 本线程至今从 WAV 解码的样本数。测试用它核对增量处理没有重读旧内容，不靠耗时。
#[doc(hidden)]
pub fn decoded_samples() -> u64 {
    DECODED.get()
}

struct WavReader {
    rate: u32,
    samples: WavSamples,
}

fn wav_err(e: hound::Error) -> DspError {
    match e {
        hound::Error::IoError(io) => DspError::Io(io),
        other => DspError::Wav(other.to_string()),
    }
}

impl SampleReader for WavReader {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, DspError> {
        let mut n = 0;
        while n < out.len() {
            let next = match &mut self.samples {
                WavSamples::Int16(it) => it.next().map(|r| r.map(|v| f32::from(v) / 32768.0)),
                WavSamples::Float(it) => it.next(),
            };
            match next {
                Some(v) => out[n] = v.map_err(wav_err)?,
                None => break,
            }
            n += 1;
        }
        DECODED.set(DECODED.get() + n as u64);
        Ok(n)
    }
}

impl SegmentSource for WavSource {
    fn open(&self) -> Result<Box<dyn SampleReader + '_>, DspError> {
        let reader = hound::WavReader::open(&self.path).map_err(wav_err)?;
        let spec = reader.spec();
        let unsupported = DspError::UnsupportedWav {
            channels: spec.channels,
            bits: spec.bits_per_sample,
        };
        if spec.channels != 1 {
            return Err(unsupported);
        }
        let samples = match (spec.sample_format, spec.bits_per_sample) {
            (hound::SampleFormat::Int, 16) => WavSamples::Int16(reader.into_samples()),
            (hound::SampleFormat::Float, 32) => WavSamples::Float(reader.into_samples()),
            _ => return Err(unsupported),
        };
        Ok(Box::new(WavReader {
            rate: spec.sample_rate,
            samples,
        }))
    }
}
