// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_dsp::{DspError, MemorySource, SegmentSource, WavSource, read_all};

fn write_wav(path: &std::path::Path, channels: u16, samples: &[i16]) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: 24_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for &s in samples {
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
}

#[test]
fn wav_roundtrip_16bit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.wav");
    let samples: Vec<i16> = (0..30_000)
        .map(|i| ((i % 200) as i16 - 100) * 300)
        .collect();
    write_wav(&path, 1, &samples);
    let audio = read_all(&WavSource::new(&path)).unwrap();
    let (rate, got) = (audio.sample_rate, audio.samples);
    assert_eq!(rate, 24_000);
    assert_eq!(got.len(), samples.len());
    for (g, s) in got.iter().zip(&samples) {
        assert_eq!(*g, f32::from(*s) / 32768.0);
    }
}

#[test]
fn rejects_stereo_wav() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.wav");
    write_wav(&path, 2, &[0; 100]);
    let err = WavSource::new(&path).open().err().unwrap();
    assert!(
        matches!(err, DspError::UnsupportedWav { channels: 2, .. }),
        "{err:?}"
    );
}

#[test]
fn missing_wav_is_io_error() {
    let err = WavSource::new("/nonexistent/x.wav").open().err().unwrap();
    assert!(matches!(err, DspError::Io(_)), "{err:?}");
}

#[test]
fn memory_source_reads_in_chunks() {
    let src = MemorySource::new(16_000, (0..10).map(|i| i as f32).collect());
    let mut r = src.open().unwrap();
    let mut buf = [0.0; 4];
    let mut got = Vec::new();
    loop {
        let n = r.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
    }
    assert_eq!(r.sample_rate(), 16_000);
    assert_eq!(got, (0..10).map(|i| i as f32).collect::<Vec<_>>());
}
