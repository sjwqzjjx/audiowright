// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! KF8（AZW3）：正文是“骨架 + 片段”分开存的，按 SKEL / FRAG 索引重组成完整 HTML。
//! 重组后的坐标就是目录（NCX）里位置用的坐标：片段插入位置 + 偏移。

use super::indx::Index;
use super::pdb::{be32, corrupt};
use crate::ImportError;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Skeleton {
    pub pos: usize,
    pub len: usize,
    pub fragments: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Fragment {
    /// 在重组后全文里的插入位置。
    pub insert: usize,
    pub len: usize,
}

pub(crate) fn skeletons(index: &Index) -> Vec<Skeleton> {
    index
        .entries
        .iter()
        .filter_map(|e| {
            let (pos, len) = e.pair(6)?;
            Some(Skeleton {
                pos: pos as usize,
                len: len as usize,
                fragments: e.first(1).unwrap_or(0) as usize,
            })
        })
        .collect()
}

pub(crate) fn fragments(index: &Index) -> Vec<Fragment> {
    index
        .entries
        .iter()
        .filter_map(|e| {
            let insert = std::str::from_utf8(&e.ident).ok()?.trim().parse().ok()?;
            let (_, len) = e.pair(6)?;
            Some(Fragment {
                insert,
                len: len as usize,
            })
        })
        .collect()
}

/// FDST 的第一段（正文 HTML 流）的结束位置。
pub(crate) fn first_flow_end(fdst: &[u8]) -> Option<usize> {
    if fdst.get(0..4)? != b"FDST" {
        return None;
    }
    let table = be32(fdst, 4)? as usize;
    be32(fdst, table + 4).map(|e| e as usize)
}

/// 按骨架顺序把片段插回去。
pub(crate) fn assemble(
    text: &[u8],
    skels: &[Skeleton],
    frags: &[Fragment],
) -> Result<Vec<u8>, ImportError> {
    let bad = || corrupt("AZW3 的正文结构索引损坏");
    let mut out = Vec::with_capacity(text.len());
    let mut next = 0usize;
    for s in skels {
        let end = s.pos.checked_add(s.len).ok_or_else(bad)?;
        let mut part = text.get(s.pos..end).ok_or_else(bad)?.to_vec();
        let mut base = end;
        for _ in 0..s.fragments {
            let f = frags.get(next).ok_or_else(bad)?;
            next += 1;
            let end = base.checked_add(f.len).ok_or_else(bad)?;
            let content = text.get(base..end).ok_or_else(bad)?;
            base = end;
            let at = f.insert.checked_sub(s.pos).ok_or_else(bad)?.min(part.len());
            part.splice(at..at, content.iter().copied());
        }
        out.extend_from_slice(&part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_fragments_in_order() {
        // 骨架 "<b></b>"（位置 0，长 7），两个片段插在 3：先 "x"，再 "y"（插入位置 4）
        let text = b"<b></b>xy";
        let skels = [Skeleton {
            pos: 0,
            len: 7,
            fragments: 2,
        }];
        let frags = [
            Fragment { insert: 3, len: 1 },
            Fragment { insert: 4, len: 1 },
        ];
        assert_eq!(assemble(text, &skels, &frags).expect("重组"), b"<b>xy</b>");
        let bad = [Fragment { insert: 3, len: 9 }];
        assert!(assemble(text, &skels[..], &bad).is_err());
    }
}
