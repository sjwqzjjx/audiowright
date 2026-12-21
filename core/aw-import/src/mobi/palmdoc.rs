// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! PalmDOC LZ77 解压，以及正文记录末尾“尾部数据”的去除。

use super::pdb::corrupt;
use crate::ImportError;

/// 解压一条 PalmDOC 记录。回溯距离非法时报“损坏”。
pub(crate) fn decompress(input: &[u8]) -> Result<Vec<u8>, ImportError> {
    let mut out = Vec::with_capacity(input.len() * 2);
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        i += 1;
        match c {
            0x01..=0x08 => {
                let end = (i + usize::from(c)).min(input.len());
                out.extend_from_slice(&input[i..end]);
                i = end;
            }
            0x00 | 0x09..=0x7F => out.push(c),
            0x80..=0xBF => {
                let Some(&next) = input.get(i) else { break };
                i += 1;
                let pair = (u16::from(c) << 8 | u16::from(next)) & 0x3FFF;
                let dist = usize::from(pair >> 3);
                let len = usize::from(pair & 7) + 3;
                if dist == 0 || dist > out.len() {
                    return Err(corrupt("正文压缩数据损坏"));
                }
                for _ in 0..len {
                    out.push(out[out.len() - dist]);
                }
            }
            0xC0..=0xFF => {
                out.push(b' ');
                out.push(c ^ 0x80);
            }
        }
    }
    Ok(out)
}

/// 去掉记录末尾的尾部数据：`flags` 的 bit1 起每个置位对应一个变长条目，bit0 是多字节重叠。
pub(crate) fn strip_trailing(record: &[u8], flags: u16) -> &[u8] {
    let mut end = record.len();
    let mut f = flags >> 1;
    while f != 0 {
        if f & 1 == 1 {
            end = end.saturating_sub(entry_size(&record[..end]));
        }
        f >>= 1;
    }
    if flags & 1 == 1 && end > 0 {
        end = end.saturating_sub(usize::from(record[end - 1] & 3) + 1);
    }
    &record[..end]
}

/// 尾部条目的大小（含自身），从末尾往前读的变长整数。
fn entry_size(d: &[u8]) -> usize {
    d[d.len().saturating_sub(4)..]
        .iter()
        .fold(0usize, |num, &v| {
            let num = if v & 0x80 != 0 { 0 } else { num };
            (num << 7) | usize::from(v & 0x7F)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_backref_and_space() {
        // "abc" + 回溯(距离 3，长度 3) + " d"（0xC0 编码）+ 两个高位字节
        let input = [b'a', b'b', b'c', 0x80, 0x18, 0xE4, 0x02, 0xE4, 0xB8];
        assert_eq!(
            decompress(&input).expect("解压"),
            b"abcabc d\xE4\xB8".to_vec()
        );
    }

    #[test]
    fn overlapping_backref() {
        // "a" + 回溯(距离 1，长度 5) = "aaaaaa"
        assert_eq!(decompress(&[b'a', 0x80, 0x0A]).expect("解压"), b"aaaaaa");
    }

    #[test]
    fn bad_distance_is_error() {
        assert!(decompress(&[0x80, 0x18]).is_err());
    }

    #[test]
    fn trailing_entries() {
        let rec = [b'x', b'y', 0x00, 0x81, 0x82];
        assert_eq!(strip_trailing(&rec, 0b11), b"xy");
        assert_eq!(strip_trailing(&rec[..3], 0b01), b"xy");
        // 多字节重叠 2 个字节：最后一字节低 2 位是 2 → 去掉 3 个字节
        assert_eq!(strip_trailing(&[b'x', 0xE4, 0xB8, 0x02], 0b01), b"x");
        assert_eq!(strip_trailing(b"", 0b11), b"");
    }
}
