// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! INDX 索引：头记录（TAGX 标签表）+ 数据记录（IDXT 条目表）+ CNCX 字符串记录。
//! NCX（目录）、KF8 的 SKEL（骨架）和 FRAG（片段）都是这种结构。

use std::collections::HashMap;

use super::pdb::{Pdb, be16, be32, corrupt};
use crate::ImportError;

/// CNCX 字符串的键：记录序号 × 0x10000 + 记录内偏移。
const CNCX_RECORD_SPAN: u32 = 0x10000;

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// 条目名（NCX 是序号，FRAG 是十进制插入位置）。
    pub ident: Vec<u8>,
    pub tags: HashMap<u8, Vec<u32>>,
}

impl Entry {
    pub fn first(&self, tag: u8) -> Option<u32> {
        self.tags.get(&tag).and_then(|v| v.first().copied())
    }

    pub fn pair(&self, tag: u8) -> Option<(u32, u32)> {
        match self.tags.get(&tag)?.as_slice() {
            [a, b, ..] => Some((*a, *b)),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Index {
    pub entries: Vec<Entry>,
    /// CNCX 里的原始字节（按书的编码解码由调用方做）。
    pub cncx: HashMap<u32, Vec<u8>>,
}

#[derive(Debug, Clone, Copy)]
struct TagDef {
    tag: u8,
    per_entry: u8,
    mask: u8,
    end: bool,
}

/// 读第 `first` 条记录开始的一组索引。
pub(crate) fn read(pdb: &Pdb<'_>, first: usize) -> Result<Index, ImportError> {
    let bad = || corrupt("目录索引损坏");
    let head = pdb.record(first).ok_or_else(bad)?;
    if head.get(0..4) != Some(b"INDX") {
        return Err(bad());
    }
    let header_len = be32(head, 4).ok_or_else(bad)? as usize;
    let count = be32(head, 24).ok_or_else(bad)? as usize;
    let cncx_count = be32(head, 52).unwrap_or(0) as usize;
    let (control_bytes, defs) = tagx(head.get(header_len..).ok_or_else(bad)?).ok_or_else(bad)?;
    let mut index = Index::default();
    for i in 1..=count {
        let rec = first
            .checked_add(i)
            .and_then(|r| pdb.record(r))
            .ok_or_else(bad)?;
        read_entries(rec, control_bytes, &defs, &mut index.entries).ok_or_else(bad)?;
    }
    for j in 0..cncx_count {
        let rec = first
            .checked_add(count)
            .and_then(|r| r.checked_add(1 + j))
            .and_then(|r| pdb.record(r))
            .ok_or_else(bad)?;
        let base = u32::try_from(j)
            .ok()
            .and_then(|j| j.checked_mul(CNCX_RECORD_SPAN))
            .ok_or_else(bad)?;
        read_cncx(rec, base, &mut index.cncx);
    }
    Ok(index)
}

fn tagx(d: &[u8]) -> Option<(usize, Vec<TagDef>)> {
    if d.get(0..4)? != b"TAGX" {
        return None;
    }
    let len = be32(d, 4)? as usize;
    let control_bytes = be32(d, 8)? as usize;
    let defs = d
        .get(12..len)?
        .chunks_exact(4)
        .map(|c| TagDef {
            tag: c[0],
            per_entry: c[1],
            mask: c[2],
            end: c[3] == 1,
        })
        .collect();
    Some((control_bytes, defs))
}

fn read_entries(
    rec: &[u8],
    control_bytes: usize,
    defs: &[TagDef],
    out: &mut Vec<Entry>,
) -> Option<()> {
    let idxt = be32(rec, 20)? as usize;
    let n = be32(rec, 24)? as usize;
    if rec.get(idxt..idxt + 4)? != b"IDXT" {
        return None;
    }
    let mut starts = (0..n)
        .map(|j| be16(rec, idxt + 4 + 2 * j).map(usize::from))
        .collect::<Option<Vec<usize>>>()?;
    starts.push(idxt);
    for w in starts.windows(2) {
        let (start, end) = (w[0], w[1]);
        let text_len = usize::from(*rec.get(start)?);
        let ident = rec.get(start + 1..start + 1 + text_len)?.to_vec();
        let data = rec.get(start + 1 + text_len..end.max(start + 1 + text_len))?;
        let tags = tag_map(data, control_bytes, defs)?;
        out.push(Entry { ident, tags });
    }
    Some(())
}

/// 按 TAGX 解出一个条目的各标签值。
fn tag_map(data: &[u8], control_bytes: usize, defs: &[TagDef]) -> Option<HashMap<u8, Vec<u32>>> {
    enum Count {
        Values(usize),
        Bytes(usize),
    }
    let mut pending = Vec::new();
    let mut ci = 0usize;
    let mut pos = control_bytes;
    for d in defs {
        if d.end {
            ci += 1;
            continue;
        }
        if d.mask == 0 {
            continue;
        }
        let value = data.get(ci)? & d.mask;
        if value == 0 {
            continue;
        }
        if value == d.mask && d.mask.count_ones() > 1 {
            let (v, used) = vwi(data, pos)?;
            pos += used;
            pending.push((d, Count::Bytes(v as usize)));
        } else {
            pending.push((
                d,
                Count::Values(usize::from(value >> d.mask.trailing_zeros())),
            ));
        }
    }
    let mut map = HashMap::new();
    for (d, count) in pending {
        let mut values = Vec::new();
        match count {
            Count::Values(n) => {
                for _ in 0..n * usize::from(d.per_entry) {
                    let (v, used) = vwi(data, pos)?;
                    pos += used;
                    values.push(v);
                }
            }
            Count::Bytes(total) => {
                let end = pos + total;
                while pos < end {
                    let (v, used) = vwi(data, pos)?;
                    pos += used;
                    values.push(v);
                }
            }
        }
        map.insert(d.tag, values);
    }
    Some(map)
}

/// 正向变长整数：7 位一组，高位在前，最后一个字节的最高位为 1。返回（值，用掉的字节数）。
pub(crate) fn vwi(d: &[u8], at: usize) -> Option<(u32, usize)> {
    let mut value = 0u32;
    for (i, &b) in d.get(at..)?.iter().enumerate().take(5) {
        value = (value << 7) | u32::from(b & 0x7F);
        if b & 0x80 != 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn read_cncx(rec: &[u8], base: u32, out: &mut HashMap<u32, Vec<u8>>) {
    let mut pos = 0usize;
    while pos < rec.len() && rec[pos] != 0 {
        let Some((len, used)) = vwi(rec, pos) else {
            break;
        };
        let start = pos + used;
        let Some(bytes) = rec.get(start..start + len as usize) else {
            break;
        };
        let Some(key) = u32::try_from(pos).ok().and_then(|p| base.checked_add(p)) else {
            break;
        };
        out.insert(key, bytes.to_vec());
        pos = start + len as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_width() {
        assert_eq!(vwi(&[0x85], 0), Some((5, 1)));
        assert_eq!(vwi(&[0x01, 0x80], 0), Some((128, 2)));
        assert_eq!(vwi(&[0x01], 0), None);
    }

    #[test]
    fn multi_bit_mask_counts() {
        // tag 1：掩码 0x03，控制字节的值 2 → 读 2 个值；tag 6：掩码 0x0C 全置位 → 按字节数读
        let defs = [
            TagDef {
                tag: 1,
                per_entry: 1,
                mask: 0x03,
                end: false,
            },
            TagDef {
                tag: 6,
                per_entry: 2,
                mask: 0x0C,
                end: false,
            },
            TagDef {
                tag: 0,
                per_entry: 0,
                mask: 0,
                end: true,
            },
        ];
        // 控制字节之后：先是 tag 6 的字节数（2），再是 tag 1 的两个值，最后是 tag 6 的两个值
        let data = [0x02 | 0x0C, 0x82, 0x82, 0x83, 0x81, 0x84];
        let map = tag_map(&data, 1, &defs).expect("解析");
        assert_eq!(map[&1], [2, 3]);
        assert_eq!(map[&6], [1, 4]);
    }
}
