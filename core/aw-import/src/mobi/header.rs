// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! record0：PalmDOC 头（压缩、正文长度、记录数、加密）、MOBI 头、EXTH 元数据。
//! 偏移量都相对 record0 开头。

use super::pdb::{be16, be32, corrupt};
use crate::ImportError;

/// 索引字段的“没有”。
const NULL: u32 = 0xFFFF_FFFF;
/// 压缩方式：不压缩 / PalmDOC / HUFF-CDIC。
pub(crate) const COMPRESSION_NONE: u16 = 1;
pub(crate) const COMPRESSION_PALMDOC: u16 = 2;
pub(crate) const COMPRESSION_HUFF: u16 = 17480;

#[derive(Debug, Default, Clone)]
pub(crate) struct Exth {
    pub author: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    /// 组合文件里 KF8 部分 record0 的记录号。
    pub kf8_boundary: Option<u32>,
    /// 封面相对首图记录的偏移。
    pub cover_offset: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct Header {
    pub compression: u16,
    pub text_length: u32,
    pub record_count: u16,
    pub encryption: u16,
    /// 65001 = UTF-8，1252 = Windows-1252。
    pub encoding: u32,
    pub version: u32,
    pub first_image: Option<u32>,
    pub full_name: Option<String>,
    pub extra_flags: u16,
    pub ncx_index: Option<u32>,
    pub fdst_index: Option<u32>,
    pub frag_index: Option<u32>,
    pub skel_index: Option<u32>,
    pub exth: Exth,
}

impl Header {
    pub fn is_utf8(&self) -> bool {
        self.encoding == 65001
    }

    pub fn is_kf8(&self) -> bool {
        self.version >= 8 && self.skel_index.is_some() && self.frag_index.is_some()
    }

    pub fn parse(r0: &[u8]) -> Result<Self, ImportError> {
        let bad = || corrupt("MOBI 头不完整");
        let compression = be16(r0, 0).ok_or_else(bad)?;
        let text_length = be32(r0, 4).ok_or_else(bad)?;
        let record_count = be16(r0, 8).ok_or_else(bad)?;
        let encryption = be16(r0, 12).ok_or_else(bad)?;
        let mut h = Self {
            compression,
            text_length,
            record_count,
            encryption,
            encoding: 1252,
            version: 0,
            first_image: None,
            full_name: None,
            extra_flags: 0,
            ncx_index: None,
            fdst_index: None,
            frag_index: None,
            skel_index: None,
            exth: Exth::default(),
        };
        if r0.get(16..20) != Some(b"MOBI") {
            // 纯 PalmDOC：没有 MOBI 头
            return Ok(h);
        }
        let header_len = be32(r0, 20).ok_or_else(bad)? as usize;
        let field = |at: usize| (16 + header_len >= at + 4).then(|| be32(r0, at)).flatten();
        let index = |at: usize| field(at).filter(|&v| v != NULL);
        h.encoding = field(28).unwrap_or(1252);
        h.version = field(36).unwrap_or(0);
        h.first_image = index(108);
        h.full_name = full_name(r0, field(84), field(88), h.is_utf8());
        if header_len >= 0xE4 {
            h.extra_flags = be16(r0, 242).unwrap_or(0);
        }
        h.ncx_index = index(244);
        if h.version >= 8 {
            h.fdst_index = index(192);
            h.frag_index = index(248);
            h.skel_index = index(252);
        }
        if field(128).is_some_and(|f| f & 0x40 != 0) {
            h.exth = parse_exth(r0.get(16 + header_len..).unwrap_or(&[]), h.is_utf8());
        }
        Ok(h)
    }
}

fn full_name(r0: &[u8], offset: Option<u32>, len: Option<u32>, utf8: bool) -> Option<String> {
    let (o, l) = (offset? as usize, len? as usize);
    let bytes = r0.get(o..o.checked_add(l)?)?;
    let s = decode(bytes, utf8);
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// 按书的编码解码一段字节（UTF-8 或 Windows-1252）。
pub(crate) fn decode(bytes: &[u8], utf8: bool) -> String {
    if utf8 {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
    }
}

fn parse_exth(d: &[u8], utf8: bool) -> Exth {
    let mut e = Exth::default();
    if d.get(0..4) != Some(b"EXTH") {
        return e;
    }
    let count = be32(d, 8).unwrap_or(0);
    let mut at = 12usize;
    for _ in 0..count {
        let (Some(kind), Some(len)) = (be32(d, at), be32(d, at + 4)) else {
            break;
        };
        let len = len as usize;
        let Some(value) = at
            .checked_add(len)
            .and_then(|end| d.get(at + 8..end))
            .filter(|_| len >= 8)
        else {
            break;
        };
        let text = || {
            let s = decode(value, utf8).trim().to_string();
            (!s.is_empty()).then_some(s)
        };
        match kind {
            100 if e.author.is_none() => e.author = text(),
            503 => e.title = text(),
            524 => e.language = text(),
            121 => e.kf8_boundary = be32(value, 0).filter(|&v| v != NULL),
            201 => e.cover_offset = be32(value, 0).filter(|&v| v != NULL),
            _ => {}
        }
        at += len;
    }
    e
}
