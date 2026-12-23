// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 只从工程 sounds 目录读取已校验的、内容寻址的 48 kHz 原始 PCM。
//! 每次重开都核查文件身份和时间，播放中只读取请求的帧区间。
use super::MixSettings;
use aw_dsp::DspError;
use ring::digest::{Context, SHA256};
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Mutex, OnceLock},
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    time: Option<std::time::SystemTime>,
    #[cfg(unix)]
    node: (u64, u64, i64, i64),
}
fn stamp(m: &Metadata) -> Stamp {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Stamp {
        len: m.len(),
        time: m.modified().ok(),
        #[cfg(unix)]
        node: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
    }
}
impl Stamp {
    /// 已打开的句柄只看内容有没有被改写。同名文件被改名覆盖、增减硬链接只动 ctime，
    /// 句柄仍指向原来的内容，不能因此中断播放或导出。
    fn same_content(&self, other: &Self) -> bool {
        #[cfg(unix)]
        let node = (self.node.0, self.node.1) == (other.node.0, other.node.1);
        #[cfg(not(unix))]
        let node = true;
        node && self.len == other.len && self.time == other.time
    }
}
#[derive(Debug)]
pub(super) struct Source {
    file: Mutex<File>,
    stamp: Stamp,
}
type Verified = VecDeque<(Stamp, String)>;
static VERIFIED: OnceLock<Mutex<Verified>> = OnceLock::new();

impl Source {
    pub(super) fn open(
        root: &Path,
        s: &MixSettings,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, DspError> {
        let path = root.join(format!("{}.f32", s.fingerprint));
        let missing = || {
            DspError::Wav(format!(
                "素材「{}」缺失或内容不符，请在素材库重连或静音该轨",
                s.name
            ))
        };
        if !root.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !path.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            return Err(missing());
        }
        let mut file = File::open(&path).map_err(|_| missing())?;
        let key = stamp(&file.metadata()?);
        if key.len != s.frames as u64 * 8 {
            return Err(missing());
        }
        let cache = VERIFIED.get_or_init(Default::default);
        let seen = cfg!(unix)
            && cache
                .lock()
                .is_ok_and(|v| v.iter().any(|(k, h)| k == &key && h == &s.fingerprint));
        if !seen {
            let mut ctx = Context::new(&SHA256);
            let mut bytes = vec![0; 128 * 1024];
            loop {
                if stop() {
                    return Err(DspError::Cancelled);
                }
                let n = file.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                ctx.update(&bytes[..n]);
            }
            let hash = ctx
                .finish()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            if hash != s.fingerprint || key != stamp(&file.metadata()?) {
                return Err(missing());
            }
            if let Ok(mut v) = cache.lock() {
                v.push_front((key.clone(), hash));
                v.truncate(256);
            }
        }
        Ok(Self {
            file: Mutex::new(file),
            stamp: key,
        })
    }
    pub(super) fn verify(&self) -> Result<(), DspError> {
        let file = self
            .file
            .lock()
            .map_err(|_| DspError::Wav("素材读取中断".into()))?;
        if !self.stamp.same_content(&stamp(&file.metadata()?)) {
            return Err(DspError::Wav("素材已变化，请重新打开音轨".into()));
        }
        Ok(())
    }
    pub(super) fn read(&self, frame: u64, n: usize) -> Result<Vec<f32>, DspError> {
        let mut bytes = vec![0; n * 8];
        let mut file = self
            .file
            .lock()
            .map_err(|_| DspError::Wav("素材读取中断".into()))?;
        if !self.stamp.same_content(&stamp(&file.metadata()?)) {
            return Err(DspError::Wav("素材已变化，请重新打开音轨".into()));
        }
        file.seek(SeekFrom::Start(frame * 8))?;
        file.read_exact(&mut bytes)?;
        let samples: Vec<_> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        if samples.iter().any(|x| !x.is_finite() || x.abs() > 16.) {
            return Err(DspError::Wav("素材样本无效".into()));
        }
        Ok(samples)
    }
}
