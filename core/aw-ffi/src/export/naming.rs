// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出文件名：替换非法字符，已存在时加“ (2)”“ (3)”…，不覆盖。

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

/// 第一个“所有后缀的文件都不存在、也不在 `taken` 里”的文件名主体。
pub(crate) fn unique_base(dir: &Path, base: &str, exts: &[&str], taken: &[PathBuf]) -> String {
    let free = |b: &str| {
        exts.iter().all(|e| {
            let p = with_ext(dir, b, e);
            !p.exists() && !taken.contains(&p)
        })
    };
    if free(base) {
        return base.to_string();
    }
    (2u32..)
        .map(|n| format!("{base} ({n})"))
        .find(|b| free(b))
        .expect("总能找到不重名的文件名")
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
    fn unique_base_adds_number() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(unique_base(dir.path(), "书", &["m4b", "srt"], &[]), "书");
        std::fs::write(dir.path().join("书.m4b"), b"x").unwrap();
        assert_eq!(
            unique_base(dir.path(), "书", &["m4b", "srt"], &[]),
            "书 (2)"
        );
        std::fs::write(dir.path().join("书 (2).srt"), b"x").unwrap();
        assert_eq!(
            unique_base(dir.path(), "书", &["m4b", "srt"], &[]),
            "书 (3)"
        );
        let taken = vec![dir.path().join("书 (3).m4b")];
        assert_eq!(
            unique_base(dir.path(), "书", &["m4b", "srt"], &taken),
            "书 (4)"
        );
    }
}
