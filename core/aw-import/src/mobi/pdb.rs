// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! PDB 容器：78 字节头、记录表。只读，所有越界都返回 `None` 而不是 panic。

use crate::ImportError;

/// MOBI / AZW3 的类型 + 创建者。
pub(crate) const BOOKMOBI: &[u8; 8] = b"BOOKMOBI";
/// 纯 PalmDOC 文本书。
pub(crate) const TEXTREAD: &[u8; 8] = b"TEXtREAd";

const HEADER_LEN: usize = 78;

pub(crate) struct Pdb<'a> {
    data: &'a [u8],
    offsets: Vec<usize>,
    textread: bool,
}

impl<'a> Pdb<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ImportError> {
        let kind = data
            .get(60..68)
            .ok_or_else(|| corrupt("文件太短，不是 MOBI 文件"))?;
        if kind != BOOKMOBI && kind != TEXTREAD {
            return Err(corrupt("不是 MOBI / AZW3 文件（文件头类型不对）"));
        }
        let count = usize::from(be16(data, 76).ok_or_else(|| corrupt("缺少记录数"))?);
        let offsets = (0..count)
            .map(|i| be32(data, HEADER_LEN + i * 8).map(|v| v as usize))
            .collect::<Option<Vec<usize>>>()
            .ok_or_else(|| corrupt("记录表不完整"))?;
        if offsets.is_empty() || offsets.windows(2).any(|w| w[0] > w[1]) {
            return Err(corrupt("记录表损坏"));
        }
        if offsets.last().is_some_and(|&o| o > data.len()) {
            return Err(corrupt("记录表指向文件之外"));
        }
        Ok(Self {
            data,
            offsets,
            textread: kind == TEXTREAD,
        })
    }

    /// 纯 PalmDOC 文本书（没有 HTML）。
    pub fn is_textread(&self) -> bool {
        self.textread
    }

    /// 第 `i` 条记录的字节。
    pub fn record(&self, i: usize) -> Option<&'a [u8]> {
        let start = *self.offsets.get(i)?;
        let end = self.offsets.get(i + 1).copied().unwrap_or(self.data.len());
        self.data.get(start..end)
    }
}

pub(crate) fn corrupt(msg: &str) -> ImportError {
    ImportError::Corrupt(msg.to_string())
}

pub(crate) fn be16(d: &[u8], at: usize) -> Option<u16> {
    d.get(at..at.checked_add(2)?)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
}

pub(crate) fn be32(d: &[u8], at: usize) -> Option<u32> {
    d.get(at..at.checked_add(4)?)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
