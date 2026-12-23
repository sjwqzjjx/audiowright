// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! ISO BMFF / QuickTime box 的写入工具，以及音频轨、电影头、元数据相关的 box。
//! 结构参照 ffmpeg `-f ipod` 的输出。

use crate::{CoverFormat, FileKind, M4bMeta, cover_format};

/// 电影和章节轨统一用毫秒作为时间单位。
pub(crate) const MOVIE_TIMESCALE: u32 = 1000;
pub(crate) const SAMPLES_PER_AAC_FRAME: u32 = 1024;

/// 未指定语言（ISO-639-2 "und" 的打包形式）。
const LANGUAGE_UND: u16 = 0x55C4;
const IDENTITY_MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

pub(crate) fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len() + 8).expect("单个 box 超过 4 GB");
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

pub(crate) fn full_atom(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.push(version);
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    atom(kind, &b)
}

/// 把多个子 box 拼成一个容器 box。
pub(crate) fn container(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    atom(kind, &children.concat())
}

pub(crate) fn ftyp(kind: FileKind) -> Vec<u8> {
    let (major, compatible): (&[u8; 4], &[&[u8; 4]]) = match kind {
        FileKind::M4b => (b"M4B ", &[b"M4B ", b"M4A ", b"mp42", b"isom"]),
        FileKind::M4a => (b"M4A ", &[b"M4A ", b"mp42", b"isom"]),
    };
    let mut b = Vec::new();
    b.extend_from_slice(major);
    b.extend_from_slice(&0u32.to_be_bytes());
    for brand in compatible {
        b.extend_from_slice(*brand);
    }
    atom(b"ftyp", &b)
}

pub(crate) fn mvhd(duration_ms: u32, next_track_id: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0; 8]); // 创建、修改时间
    b.extend_from_slice(&MOVIE_TIMESCALE.to_be_bytes());
    b.extend_from_slice(&duration_ms.to_be_bytes());
    b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // 播放速率 1.0
    b.extend_from_slice(&0x0100u16.to_be_bytes()); // 音量 1.0
    b.extend_from_slice(&[0; 10]);
    IDENTITY_MATRIX
        .iter()
        .for_each(|v| b.extend_from_slice(&v.to_be_bytes()));
    b.extend_from_slice(&[0; 24]); // pre_defined
    b.extend_from_slice(&next_track_id.to_be_bytes());
    full_atom(b"mvhd", 0, 0, &b)
}

/// `enabled = false` 用于章节轨：播放器不把它当成要播放的轨道。
pub(crate) fn tkhd(track_id: u32, duration_ms: u32, enabled: bool, is_audio: bool) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&track_id.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&duration_ms.to_be_bytes());
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&[0; 4]); // layer、alternate_group
    let volume: u16 = if is_audio { 0x0100 } else { 0 };
    b.extend_from_slice(&volume.to_be_bytes());
    b.extend_from_slice(&[0; 2]);
    IDENTITY_MATRIX
        .iter()
        .for_each(|v| b.extend_from_slice(&v.to_be_bytes()));
    b.extend_from_slice(&[0; 8]); // 宽、高
    let flags = if enabled { 0x3 } else { 0 };
    full_atom(b"tkhd", 0, flags, &b)
}

/// duration 超过 u32 时写 version 1（64 位时间字段）。44.1 kHz 下 u32 采样数只够约 27 小时。
pub(crate) fn mdhd(timescale: u32, duration: u64) -> Vec<u8> {
    let mut b = Vec::new();
    let version = match u32::try_from(duration) {
        Ok(short) => {
            b.extend_from_slice(&[0; 8]);
            b.extend_from_slice(&timescale.to_be_bytes());
            b.extend_from_slice(&short.to_be_bytes());
            0
        }
        Err(_) => {
            b.extend_from_slice(&[0; 16]);
            b.extend_from_slice(&timescale.to_be_bytes());
            b.extend_from_slice(&duration.to_be_bytes());
            1
        }
    };
    b.extend_from_slice(&LANGUAGE_UND.to_be_bytes());
    b.extend_from_slice(&[0; 2]);
    full_atom(b"mdhd", version, 0, &b)
}

pub(crate) fn hdlr(handler: &[u8; 4], name: &str) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend_from_slice(handler);
    b.extend_from_slice(&[0; 12]);
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    full_atom(b"hdlr", 0, 0, &b)
}

/// 数据就在本文件里（url 自引用）。
pub(crate) fn dinf() -> Vec<u8> {
    let url = full_atom(b"url ", 0, 1, &[]);
    let mut dref = 1u32.to_be_bytes().to_vec();
    dref.extend_from_slice(&url);
    container(b"dinf", &[full_atom(b"dref", 0, 0, &dref)])
}

/// 每个样本一个 stts 条目会很长，这里把连续相同的时长合并。
pub(crate) fn stts(durations: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durations {
        match runs.last_mut() {
            Some((count, delta)) if *delta == d => *count += 1,
            _ => runs.push((1, d)),
        }
    }
    let mut b = u32_len(runs.len()).to_be_bytes().to_vec();
    for (count, delta) in runs {
        b.extend_from_slice(&count.to_be_bytes());
        b.extend_from_slice(&delta.to_be_bytes());
    }
    full_atom(b"stts", 0, 0, &b)
}

/// 所有样本时长相同（AAC 每帧 1024）：直接写一条 run，不必为每帧分配一个条目。
/// 输出和 `stts(&vec![delta; count])` 逐字节相同。
pub(crate) fn stts_uniform(count: usize, delta: u32) -> Vec<u8> {
    let runs: &[(u32, u32)] = if count == 0 {
        &[]
    } else {
        &[(u32_len(count), delta)]
    };
    let mut b = u32_len(runs.len()).to_be_bytes().to_vec();
    for (count, delta) in runs {
        b.extend_from_slice(&count.to_be_bytes());
        b.extend_from_slice(&delta.to_be_bytes());
    }
    full_atom(b"stts", 0, 0, &b)
}

/// 编辑列表：一条，从媒体时间 `media_time`（音频采样率为单位）开始，
/// 播放 `duration_ms`（电影时间单位）。用来跳过 AAC 前导、去掉尾部补齐。
pub(crate) fn edts(duration_ms: u32, media_time: u32) -> Vec<u8> {
    let mut b = 1u32.to_be_bytes().to_vec();
    b.extend_from_slice(&duration_ms.to_be_bytes());
    b.extend_from_slice(&media_time.to_be_bytes());
    b.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // media_rate 1.0
    container(b"edts", &[full_atom(b"elst", 0, 0, &b)])
}

/// AAC-LC 从任意包起播都要预读前一包以恢复重叠窗。显式声明预滚组，避免
/// AVFoundation 在编辑列表之外再次按默认前导裁掉 2112 个有效 PCM 帧。
fn aac_roll_group(packets: usize) -> [Vec<u8>; 2] {
    let mut description = b"roll".to_vec();
    description.extend_from_slice(&2u32.to_be_bytes()); // 每条描述占 2 字节
    description.extend_from_slice(&1u32.to_be_bytes());
    description.extend_from_slice(&(-1i16).to_be_bytes());
    let mut mapping = b"roll".to_vec();
    for n in [1, u32_len(packets), 1] {
        // 整条音轨的包都使用第一条描述
        mapping.extend_from_slice(&n.to_be_bytes());
    }
    [
        full_atom(b"sgpd", 1, 0, &description),
        full_atom(b"sbgp", 0, 0, &mapping),
    ]
}

/// 所有样本放在一个 chunk 里。
pub(crate) fn single_chunk_tables(sizes: &[u32], chunk_offset: u32) -> Vec<Vec<u8>> {
    let count = u32_len(sizes.len());
    let mut stsc = 1u32.to_be_bytes().to_vec();
    for v in [1, count, 1] {
        stsc.extend_from_slice(&v.to_be_bytes());
    }
    let mut stsz = vec![0; 4]; // sample_size = 0：每个样本单独给大小
    stsz.extend_from_slice(&count.to_be_bytes());
    sizes
        .iter()
        .for_each(|s| stsz.extend_from_slice(&s.to_be_bytes()));
    let mut stco = 1u32.to_be_bytes().to_vec();
    stco.extend_from_slice(&chunk_offset.to_be_bytes());
    vec![
        full_atom(b"stsc", 0, 0, &stsc),
        full_atom(b"stsz", 0, 0, &stsz),
        full_atom(b"stco", 0, 0, &stco),
    ]
}

pub(crate) fn u32_len(n: usize) -> u32 {
    u32::try_from(n).expect("条目数超过 u32")
}

/// AAC 音频轨（track_id = 1）。
pub(crate) struct AudioTrack<'a> {
    pub frame_sizes: &'a [u32],
    pub audio_specific_config: [u8; 2],
    pub sample_rate: u32,
    pub duration_ms: u32,
    pub data_offset: u32,
    pub chapter_track_id: Option<u32>,
    pub avg_bitrate: u32,
    /// 有前导时写 elst：媒体起点 = 前导样本数。
    pub priming_samples: Option<u32>,
}

impl AudioTrack<'_> {
    pub(crate) fn to_trak(&self) -> Vec<u8> {
        let mut children = vec![tkhd(1, self.duration_ms, true, true)];
        if let Some(priming) = self.priming_samples {
            children.push(edts(self.duration_ms, priming));
        }
        if let Some(id) = self.chapter_track_id {
            children.push(container(b"tref", &[atom(b"chap", &id.to_be_bytes())]));
        }
        let samples = self.frame_sizes.len() as u64 * u64::from(SAMPLES_PER_AAC_FRAME);
        let mut stbl = vec![
            self.stsd(),
            stts_uniform(self.frame_sizes.len(), SAMPLES_PER_AAC_FRAME),
        ];
        stbl.extend(single_chunk_tables(self.frame_sizes, self.data_offset));
        if self.priming_samples.is_some_and(|n| n > 0) {
            stbl.extend(aac_roll_group(self.frame_sizes.len()));
        }
        let smhd = full_atom(b"smhd", 0, 0, &[0; 4]);
        let minf = container(b"minf", &[smhd, dinf(), container(b"stbl", &stbl)]);
        let mdia = container(
            b"mdia",
            &[
                mdhd(self.sample_rate, samples),
                hdlr(b"soun", "SoundHandler"),
                minf,
            ],
        );
        children.push(mdia);
        container(b"trak", &children)
    }

    fn channels(&self) -> u16 {
        u16::from((self.audio_specific_config[1] >> 3) & 0x0F).max(1)
    }

    fn stsd(&self) -> Vec<u8> {
        let mut mp4a = vec![0; 6];
        mp4a.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
        mp4a.extend_from_slice(&[0; 8]);
        mp4a.extend_from_slice(&self.channels().to_be_bytes());
        mp4a.extend_from_slice(&16u16.to_be_bytes()); // sample size
        mp4a.extend_from_slice(&[0; 4]);
        mp4a.extend_from_slice(&(self.sample_rate << 16).to_be_bytes());
        mp4a.extend_from_slice(&self.esds());
        let mut body = 1u32.to_be_bytes().to_vec();
        body.extend_from_slice(&atom(b"mp4a", &mp4a));
        full_atom(b"stsd", 0, 0, &body)
    }

    fn esds(&self) -> Vec<u8> {
        let asc = descriptor(0x05, &self.audio_specific_config);
        let mut dec = vec![0x40, 0x15, 0, 0, 0]; // AAC、音频流、buffer size
        dec.extend_from_slice(&self.avg_bitrate.to_be_bytes()); // max
        dec.extend_from_slice(&self.avg_bitrate.to_be_bytes()); // avg
        dec.extend_from_slice(&asc);
        let mut es = vec![0, 1, 0]; // ES_ID = 1，无附加标志
        es.extend_from_slice(&descriptor(0x04, &dec));
        es.extend_from_slice(&descriptor(0x06, &[0x02]));
        full_atom(b"esds", 0, 0, &descriptor(0x03, &es))
    }
}

/// MPEG-4 描述符，长度用 4 字节的扩展编码（和 ffmpeg 一致）。
fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let len = u32_len(body.len());
    let mut out = vec![
        tag,
        0x80 | ((len >> 21) & 0x7F) as u8,
        0x80 | ((len >> 14) & 0x7F) as u8,
        0x80 | ((len >> 7) & 0x7F) as u8,
        (len & 0x7F) as u8,
    ];
    out.extend_from_slice(body);
    out
}

/// desc（短简介）的上限，超过的部分只放 ldes。
const SHORT_DESCRIPTION_BYTES: usize = 255;

/// 截到不超过 `max` 字节的字符边界。
fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// iTunes 风格的元数据（`udta/meta/ilst`）。`itun_smpb` 是 iTunSMPB 的值（无缝播放信息）。
/// 只有 M1 字段时输出与 M1 逐字节相同（新加的项都在空时不写）。
pub(crate) fn meta(m: &M4bMeta, itun_smpb: Option<&str>) -> Vec<u8> {
    const UTF8: u32 = 1;
    const JPEG: u32 = 13;
    const PNG: u32 = 14;
    const INTEGER: u32 = 21;
    const STIK_AUDIOBOOK: u8 = 2;
    let mut items = vec![
        item(b"\xA9nam", UTF8, m.title.as_bytes()),
        item(b"\xA9alb", UTF8, m.title.as_bytes()),
        item(b"\xA9ART", UTF8, m.author.as_bytes()),
    ];
    let optional: [(&[u8; 4], &str); 5] = [
        (b"\xA9wrt", &m.narrator),
        (b"\xA9day", &m.year),
        (b"\xA9gen", &m.genre),
        (
            b"desc",
            truncate_bytes(&m.description, SHORT_DESCRIPTION_BYTES),
        ),
        (b"ldes", &m.description),
    ];
    items.extend(
        optional
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| item(k, UTF8, v.as_bytes())),
    );
    items.push(item(b"stik", INTEGER, &[STIK_AUDIOBOOK]));
    if let Some(cover) = m.cover.as_deref() {
        match cover_format(cover) {
            Some(CoverFormat::Jpeg) => items.push(item(b"covr", JPEG, cover)),
            Some(CoverFormat::Png) => items.push(item(b"covr", PNG, cover)),
            None => {}
        }
    }
    if let Some(smpb) = itun_smpb {
        items.push(freeform("com.apple.iTunes", "iTunSMPB", smpb));
    }
    let mut hdlr_body = vec![0; 4];
    hdlr_body.extend_from_slice(b"mdirappl");
    hdlr_body.extend_from_slice(&[0; 9]);
    let mut body = vec![0; 4]; // meta 是 full box：version + flags
    body.extend_from_slice(&full_atom(b"hdlr", 0, 0, &hdlr_body));
    body.extend_from_slice(&container(b"ilst", &items));
    atom(b"meta", &body)
}

fn item(kind: &[u8; 4], data_type: u32, payload: &[u8]) -> Vec<u8> {
    let mut data = data_type.to_be_bytes().to_vec();
    data.extend_from_slice(&[0; 4]); // locale
    data.extend_from_slice(payload);
    container(kind, &[atom(b"data", &data)])
}

/// `----` 自由格式项：mean（命名空间）+ name + data（UTF-8）。
fn freeform(mean: &str, name: &str, value: &str) -> Vec<u8> {
    let mut data = 1u32.to_be_bytes().to_vec(); // UTF-8
    data.extend_from_slice(&[0; 4]); // locale
    data.extend_from_slice(value.as_bytes());
    container(
        b"----",
        &[
            full_atom(b"mean", 0, 0, mean.as_bytes()),
            full_atom(b"name", 0, 0, name.as_bytes()),
            atom(b"data", &data),
        ],
    )
}

/// iTunSMPB 的值：前导、尾部补齐、有效样本数（十六进制），其余字段为 0。
pub(crate) fn itun_smpb(priming: u32, padding: u32, valid_samples: u64) -> String {
    format!(
        " 00000000 {priming:08X} {padding:08X} {valid_samples:016X}{}",
        " 00000000".repeat(8)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 box 字节里找到 mdhd，返回（version, duration）。
    fn read_mdhd(bytes: &[u8]) -> (u8, u64) {
        let pos = bytes
            .windows(4)
            .position(|w| w == b"mdhd")
            .expect("没有 mdhd");
        let version = bytes[pos + 4];
        let body = &bytes[pos + 8..];
        if version == 1 {
            // creation(8) modification(8) timescale(4) duration(8)
            (
                version,
                u64::from_be_bytes(body[20..28].try_into().unwrap()),
            )
        } else {
            // creation(4) modification(4) timescale(4) duration(4)
            (
                version,
                u64::from(u32::from_be_bytes(body[12..16].try_into().unwrap())),
            )
        }
    }

    #[test]
    fn stts_uniform_matches_per_sample_stts() {
        for count in [0, 1, 704, 4_194_305] {
            assert_eq!(stts_uniform(count, 1024), stts(&vec![1024; count]));
        }
    }

    #[test]
    fn mdhd_uses_version_0_when_duration_fits_u32() {
        assert_eq!(read_mdhd(&mdhd(44_100, 1_000)), (0, 1_000));
    }

    #[test]
    fn mdhd_switches_to_version_1_for_long_durations() {
        let long = u64::from(u32::MAX) + 1;
        assert_eq!(read_mdhd(&mdhd(44_100, long)), (1, long));
    }

    #[test]
    fn audio_track_duration_does_not_overflow_for_30_hour_books() {
        // 44.1 kHz 下 4_194_305 帧 ≈ 27 小时，样本数超过 u32
        let frames = vec![1u32; 4_194_305];
        let track = AudioTrack {
            frame_sizes: &frames,
            audio_specific_config: [0x12, 0x10],
            sample_rate: 44_100,
            duration_ms: 0,
            data_offset: 0,
            chapter_track_id: None,
            avg_bitrate: 0,
            priming_samples: None,
        };
        let (_, duration) = read_mdhd(&track.to_trak());
        assert_eq!(duration, 4_194_305 * u64::from(SAMPLES_PER_AAC_FRAME));
    }
}
