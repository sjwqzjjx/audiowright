// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 段 F：响度预设、导出元数据、cue 表（经 export_book 走完整流程，假编码器记下 PCM）。

mod common;

use std::sync::{Arc, Mutex};

use aw_ffi::{
    AacEncoderSetup, AacFrameEncoder, CancelToken, EncoderError, ExportError, ExportListener,
    ExportOptions, ExportProgress, ExportSplit, ExportedFile, export_book,
};
use common::{Fixture, create, f32le, narrated, ready_chapter};

const PRIMING: u32 = 2112;

/// 假编码器：前导 + 每满 1024 个样本出一帧；记下每个文件收到的 PCM。
#[derive(Default)]
struct FakeEncoder {
    files: Mutex<Vec<Vec<f32>>>,
    pending: Mutex<u64>,
}

impl AacFrameEncoder for FakeEncoder {
    fn begin(&self, sample_rate: u32, _: u32, _: u32) -> Result<AacEncoderSetup, EncoderError> {
        self.files.lock().unwrap().push(Vec::new());
        *self.pending.lock().unwrap() = u64::from(PRIMING);
        Ok(AacEncoderSetup {
            audio_specific_config: aw_export::aac_lc_config(sample_rate, 1).unwrap().to_vec(),
            priming_samples: PRIMING,
        })
    }

    fn encode(&self, pcm_f32le: Vec<u8>) -> Result<Vec<Vec<u8>>, EncoderError> {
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

struct Quiet;

impl ExportListener for Quiet {
    fn on_progress(&self, _: ExportProgress) {}
    fn on_file_finished(&self, _: ExportedFile) {}
}

fn ready_all(f: &Fixture) {
    for c in narrated(f) {
        ready_chapter(f, c.id, &[]);
    }
}

async fn export(
    f: &Fixture,
    dir: &std::path::Path,
    split: ExportSplit,
) -> (Result<Vec<ExportedFile>, ExportError>, Arc<FakeEncoder>) {
    let enc = Arc::new(FakeEncoder::default());
    let opts = ExportOptions {
        split,
        volume_ids: None,
        out_dir: dir.to_string_lossy().into_owned(),
        bitrate_kbps: 64,
        srt: false,
    };
    let r = export_book(
        f.project.clone(),
        opts,
        enc.clone(),
        Arc::new(Quiet),
        CancelToken::new(),
    )
    .await;
    (r, enc)
}

fn hash(samples: &[f32]) -> u64 {
    samples.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, v| {
        v.to_bits().to_le_bytes().iter().fold(h, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    })
}

/// 标准预设（默认）导出的 PCM 与 M1 逐位相同。哈希在加预设之前的代码上算出。
#[tokio::test]
async fn standard_preset_export_pcm_is_unchanged_from_m1() {
    let f = create();
    ready_all(&f);
    let out = tempfile::tempdir().unwrap();
    let (r, enc) = export(&f, out.path(), ExportSplit::WholeBook).await;
    r.expect("导出");
    let pcm = enc.files.lock().unwrap()[0].clone();
    assert_eq!(
        (pcm.len(), hash(&pcm)),
        (557_760, 4_368_939_203_660_359_564)
    );
}
