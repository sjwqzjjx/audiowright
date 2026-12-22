// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 每句一个 WAV 缓存文件（单声道 16-bit PCM，采样率保持模型输出）。
//! 先写同目录的临时文件再改名，半截文件永远不会以正式文件名出现。

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aw_project::{AUDIO_CACHE_DIR, cache_file};

const TMP_MARK: &str = ".tmp-";
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GcStats {
    pub removed_files: u32,
    pub removed_bytes: u64,
    /// 本轮没有清理（导出正持有清理锁），与“没有可删的文件”区分开。
    pub skipped: bool,
}

/// 缓存占用：全部文件，和其中不被任何句子引用、可以清理掉的部分（含写了一半的临时文件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheUsage {
    pub total_files: u32,
    pub total_bytes: u64,
    pub reclaimable_files: u32,
    pub reclaimable_bytes: u64,
}

/// 缓存目录里的一个文件。
struct Entry {
    path: PathBuf,
    len: u64,
    /// 被句子引用的正式文件；否则可以删。
    keep: bool,
}

#[derive(Debug, Clone)]
pub struct AudioCache {
    project_dir: PathBuf,
}

impl AudioCache {
    pub fn new(project_dir: &Path) -> Self {
        Self {
            project_dir: project_dir.to_path_buf(),
        }
    }

    pub fn path(&self, key: &str) -> PathBuf {
        cache_file(&self.project_dir, key)
    }

    /// 文件存在且能读出 WAV 头和完整数据长度时返回时长（毫秒），否则视为未命中。
    pub fn probe(&self, key: &str) -> Option<u32> {
        let path = self.path(key);
        let reader = hound::WavReader::open(&path).ok()?;
        let spec = reader.spec();
        let frames = u64::from(reader.duration());
        let expected = frames * u64::from(spec.channels) * u64::from(spec.bits_per_sample / 8);
        let size = std::fs::metadata(&path).ok()?.len();
        if spec.sample_rate == 0 || size < expected {
            return None;
        }
        u32::try_from(frames * 1000 / u64::from(spec.sample_rate)).ok()
    }

    /// 把小端 Float32 PCM 写成 16-bit WAV（采样夹到 [-1, 1]），返回时长（毫秒）。
    pub fn write(&self, key: &str, sample_rate: u32, pcm_f32le: &[u8]) -> io::Result<u32> {
        if sample_rate == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "采样率为 0"));
        }
        let path = self.path(key);
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("缓存路径没有上级目录"))?;
        std::fs::create_dir_all(dir)?;
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("{key}.wav{TMP_MARK}{}-{n}", std::process::id()));
        let result = write_wav(&tmp, sample_rate, pcm_f32le).and_then(|frames| {
            std::fs::rename(&tmp, &path)?;
            Ok(frames)
        });
        match result {
            Ok(frames) => {
                Ok(u32::try_from(frames * 1000 / u64::from(sample_rate)).unwrap_or(u32::MAX))
            }
            Err(e) => {
                // 尽力删掉临时文件；删不掉留给 gc，不能掩盖原来的错误
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// 删掉不被任何句子引用的缓存文件和所有临时文件。
    pub fn gc(&self, referenced: &HashSet<String>) -> io::Result<GcStats> {
        let mut stats = GcStats::default();
        self.walk(referenced, &mut |e| {
            if !e.keep {
                std::fs::remove_file(&e.path)?;
                stats.removed_files += 1;
                stats.removed_bytes += e.len;
            }
            Ok(())
        })?;
        Ok(stats)
    }

    /// 只统计不删除：当前占用和 `gc` 能回收的大小。
    pub fn usage(&self, referenced: &HashSet<String>) -> io::Result<CacheUsage> {
        let mut u = CacheUsage::default();
        self.walk(referenced, &mut |e| {
            u.total_files += 1;
            u.total_bytes += e.len;
            if !e.keep {
                u.reclaimable_files += 1;
                u.reclaimable_bytes += e.len;
            }
            Ok(())
        })?;
        Ok(u)
    }

    /// 逐个访问缓存目录里的普通文件。没有缓存目录时什么也不做。
    fn walk(
        &self,
        referenced: &HashSet<String>,
        visit: &mut dyn FnMut(Entry) -> io::Result<()>,
    ) -> io::Result<()> {
        let root = self.project_dir.join(AUDIO_CACHE_DIR);
        let dirs = match std::fs::read_dir(&root) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for dir in dirs {
            let dir = dir?;
            if !dir.file_type()?.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(dir.path())? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let keep = !name.contains(TMP_MARK)
                    && name
                        .strip_suffix(".wav")
                        .is_some_and(|k| referenced.contains(k));
                visit(Entry {
                    path: entry.path(),
                    len: entry.metadata()?.len(),
                    keep,
                })?;
            }
        }
        Ok(())
    }
}

/// 写 WAV，返回帧数。逐个采样写，不额外分配整句的整数缓冲。
fn write_wav(path: &Path, sample_rate: u32, pcm_f32le: &[u8]) -> io::Result<u64> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(hound_err)?;
    let mut frames = 0u64;
    for b in pcm_f32le.chunks_exact(4) {
        let s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let s = if s.is_nan() { 0.0 } else { s.clamp(-1.0, 1.0) };
        // 已夹到 [-1, 1]，乘积在 i16 范围内
        #[allow(clippy::cast_possible_truncation)]
        w.write_sample((s * f32::from(i16::MAX)).round() as i16)
            .map_err(hound_err)?;
        frames += 1;
    }
    w.finalize().map_err(hound_err)?;
    Ok(frames)
}

fn hound_err(e: hound::Error) -> io::Error {
    match e {
        hound::Error::IoError(e) => e,
        other => io::Error::other(other.to_string()),
    }
}
