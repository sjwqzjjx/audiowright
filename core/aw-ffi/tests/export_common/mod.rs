// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出测试的共用部分：假编码器、进度记录、导出选项和小工具。
//! 依赖测试根里的 `mod common;`（建项目、写假缓存）。

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use crate::common::{Fixture, f32le, narrated, ready_chapter};
use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportError, ExportListener,
    ExportOptions, ExportPhase, ExportProgress, ExportSplit, ExportedFile, export_book,
};

pub const PRIMING: u32 = 2112;

/// 假编码器：前导 + 输入每满 1024 个样本出一帧；记下每个文件收到的 PCM。
#[derive(Default)]
pub struct FakeEncoder {
    pub files: Mutex<Vec<Vec<f32>>>,
    pub pending: Mutex<u64>,
    pub fail_encode: bool,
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
pub struct Progress {
    pub events: Mutex<Vec<ExportProgress>>,
    pub finished: Mutex<Vec<ExportedFile>>,
    pub cancel_on_encoding: Option<Arc<CancelToken>>,
    pub cancel_at_file: u32,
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

pub fn options(dir: &std::path::Path, split: ExportSplit, srt: bool) -> ExportOptions {
    ExportOptions {
        split,
        volume_ids: None,
        out_dir: dir.to_string_lossy().into_owned(),
        bitrate_kbps: 64,
        srt,
        accept_mix_issues: false,
    }
}

pub async fn run(
    f: &Fixture,
    opts: ExportOptions,
    enc: Arc<FakeEncoder>,
    listener: Arc<Progress>,
    cancel: Arc<CancelToken>,
) -> Result<Vec<ExportedFile>, ExportError> {
    export_book(f.project.clone(), opts, enc, listener, cancel).await
}

pub async fn simple(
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

pub fn ready_all(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

pub fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

pub fn title(f: &Fixture) -> String {
    f.project.summary().unwrap().title
}
