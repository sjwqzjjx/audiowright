// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出文件名：替换非法字符，已存在时加“ (2)”“ (3)”…，不覆盖。
//!
//! 选中的名字在开始写之前用 `create_new` 建空的占位文件占住（原子操作）：同时进行的另一个
//! 导出、或者用户这时放进来的同名文件，都不会和本次导出抢同一个名字，临时文件
//! （`<名字>.partial…`）也就不会共用。写成功后由改名覆盖占位文件；没写成就删掉占位。

use std::path::{Path, PathBuf};

/// 文件名主体最多这么多字节（APFS 单个文件名上限 255 字节，留出后缀和“ (99)”）。
const MAX_BASE_BYTES: usize = 200;
const ILLEGAL: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// 非法字符和控制字符换成 `_`，去掉首尾空白和点；空了用“未命名”。
pub(crate) fn sanitize_file_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if ILLEGAL.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let end = (0..=trimmed.len().min(MAX_BASE_BYTES))
        .rev()
        .find(|&i| trimmed.is_char_boundary(i))
        .unwrap_or(0);
    let cut = trimmed[..end].trim_end();
    if cut.is_empty() {
        "未命名".to_string()
    } else {
        cut.to_string()
    }
}

fn with_ext(dir: &Path, base: &str, ext: &str) -> PathBuf {
    dir.join(format!("{base}.{ext}"))
}

/// 本次导出占住的输出文件（空的占位文件）。没调 `commit` 就丢弃时删掉它们。
pub(crate) struct Reserved {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl Reserved {
    /// 文件已经写好（改名覆盖了占位），不再删除。
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        if !self.committed {
            for p in &self.paths {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// 逐个建占位文件；有一个已存在就撤掉已建的，返回 `None`。
fn try_reserve(dir: &Path, base: &str, exts: &[&str]) -> std::io::Result<Option<Reserved>> {
    let mut reserved = Reserved {
        paths: Vec::new(),
        committed: false,
    };
    for e in exts {
        let p = with_ext(dir, base, e);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(_) => reserved.paths.push(p),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
            Err(err) => return Err(err),
        }
    }
    Ok(Some(reserved))
}

/// 第一个“所有后缀的文件都不存在”的文件名主体，并原子地占住这些文件。
pub(crate) fn reserve_base(
    dir: &Path,
    base: &str,
    exts: &[&str],
) -> std::io::Result<(String, Reserved)> {
    let candidates =
        std::iter::once(base.to_string()).chain((2u32..).map(|n| format!("{base} ({n})")));
    for b in candidates {
        if exts.iter().any(|e| with_ext(dir, &b, e).exists()) {
            continue;
        }
        if let Some(r) = try_reserve(dir, &b, exts)? {
            return Ok((b, r));
        }
    }
    unreachable!("序号用完之前总能找到不重名的文件名")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_replaces_illegal_and_trims() {
        assert_eq!(
            sanitize_file_name("a/b:c*d?e\"f<g>h|i\\j"),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(sanitize_file_name("  .第一章\t. "), "第一章_");
        assert_eq!(sanitize_file_name("..."), "未命名");
        assert_eq!(sanitize_file_name("西游记"), "西游记");
        let long = "长".repeat(100);
        let s = sanitize_file_name(&long);
        assert!(s.len() <= MAX_BASE_BYTES && s.chars().all(|c| c == '长'));
    }

    #[test]
    fn reserve_adds_number_and_holds_name() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let (b1, r1) = reserve_base(d, "书", &["m4b", "srt"]).unwrap();
        assert_eq!(b1, "书");
        assert!(d.join("书.m4b").exists() && d.join("书.srt").exists());
        // 占住期间另一个导出拿到下一个序号
        let (b2, r2) = reserve_base(d, "书", &["m4b", "srt"]).unwrap();
        assert_eq!(b2, "书 (2)");
        std::fs::write(d.join("书 (3).srt"), b"x").unwrap();
        let (b3, r3) = reserve_base(d, "书", &["m4b", "srt"]).unwrap();
        assert_eq!(b3, "书 (4)");
        // 没 commit 的占位在丢弃时删掉；commit 的保留
        drop(r2);
        assert!(!d.join("书 (2).m4b").exists());
        r1.commit();
        assert!(d.join("书.m4b").exists());
        drop(r3);
        assert!(!d.join("书 (4).srt").exists());
        assert!(d.join("书 (3).srt").exists());
    }
}
