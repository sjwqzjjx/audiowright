// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试用的最小 MP4 box 读取器。

#![allow(dead_code)]

/// 一个 box：类型、box 内容（不含头部）、在文件里的起始偏移。
#[derive(Debug, Clone)]
pub struct Atom<'a> {
    pub kind: [u8; 4],
    pub body: &'a [u8],
    pub offset: usize,
}

/// 列出 `data[start..end]` 里的顶层 box。
pub fn children(data: &[u8], start: usize, end: usize) -> Vec<Atom<'_>> {
    let mut out = Vec::new();
    let mut off = start;
    while off + 8 <= end {
        let size = u32::from_be_bytes(data[off..off + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[off + 4..off + 8].try_into().unwrap();
        let (hdr, size) = match size {
            1 => (
                16,
                u64::from_be_bytes(data[off + 8..off + 16].try_into().unwrap()) as usize,
            ),
            0 => (8, end - off),
            s => (8, s),
        };
        assert!(
            size >= hdr && off + size <= end,
            "box {:?} 越界",
            String::from_utf8_lossy(&kind)
        );
        out.push(Atom {
            kind,
            body: &data[off + hdr..off + size],
            offset: off + hdr,
        });
        off += size;
    }
    out
}

/// 有些 box 的子 box 前面有固定字段，需要跳过的字节数。
fn skip_for(kind: &[u8; 4]) -> usize {
    match kind {
        b"meta" => 4,
        b"stsd" => 8,
        _ => 0,
    }
}

/// 按路径找所有匹配的 box，例如 `find_all(&data, &["moov", "trak"])`。
pub fn find_all<'a>(data: &'a [u8], path: &[&str]) -> Vec<Atom<'a>> {
    let mut current = children(data, 0, data.len());
    for (depth, name) in path.iter().enumerate() {
        let matched: Vec<Atom<'a>> = current
            .into_iter()
            .filter(|a| a.kind == name.as_bytes())
            .collect();
        if depth + 1 == path.len() {
            return matched;
        }
        current = matched
            .iter()
            .flat_map(|a| {
                let skip = skip_for(&a.kind);
                children(data, a.offset + skip, a.offset + a.body.len())
            })
            .collect();
    }
    current
}

pub fn find<'a>(data: &'a [u8], path: &[&str]) -> Option<Atom<'a>> {
    find_all(data, path).into_iter().next()
}

pub fn be_u32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

pub fn be_u64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

/// 解析 chpl：返回 (起点 100ns 单位, 标题)。
pub fn parse_chpl(body: &[u8]) -> Vec<(u64, String)> {
    let count = body[8] as usize;
    let mut off = 9;
    (0..count)
        .map(|_| {
            let start = be_u64(body, off);
            let len = body[off + 8] as usize;
            let title = String::from_utf8(body[off + 9..off + 9 + len].to_vec()).unwrap();
            off += 9 + len;
            (start, title)
        })
        .collect()
}

/// 某条轨道的 handler 类型（"soun" 或 "text"）。
pub fn handler_of(data: &[u8], trak: &Atom) -> [u8; 4] {
    let mdia = children(data, trak.offset, trak.offset + trak.body.len())
        .into_iter()
        .find(|a| &a.kind == b"mdia")
        .unwrap();
    let hdlr = children(data, mdia.offset, mdia.offset + mdia.body.len())
        .into_iter()
        .find(|a| &a.kind == b"hdlr")
        .unwrap();
    hdlr.body[8..12].try_into().unwrap()
}

/// 在某条轨道里按路径找 box（路径从 trak 下一层开始）。
pub fn find_in<'a>(data: &'a [u8], parent: &Atom<'a>, path: &[&str]) -> Option<Atom<'a>> {
    let mut current = children(data, parent.offset, parent.offset + parent.body.len());
    for (depth, name) in path.iter().enumerate() {
        let hit = current.into_iter().find(|a| a.kind == name.as_bytes())?;
        if depth + 1 == path.len() {
            return Some(hit);
        }
        let skip = skip_for(&hit.kind);
        current = children(data, hit.offset + skip, hit.offset + hit.body.len());
    }
    None
}
