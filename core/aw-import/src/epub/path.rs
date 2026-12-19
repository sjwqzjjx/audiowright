// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! EPUB 包内路径：相对路径解析、百分号解码。

/// 包内位置：文件路径 + 可选锚点。
pub type Location = (String, Option<String>);

/// 以 `base_file` 所在目录为基准解析 `href`，返回包内完整路径和锚点。
pub fn resolve(base_file: &str, href: &str) -> Location {
    let (path_part, frag) = match href.split_once('#') {
        Some((p, f)) => (p, Some(percent_decode(f)).filter(|f| !f.is_empty())),
        None => (href, None),
    };
    if path_part.is_empty() {
        return (base_file.to_string(), frag);
    }
    let dir = base_file.rsplit_once('/').map_or("", |(d, _)| d);
    let joined = if path_part.starts_with('/') || dir.is_empty() {
        path_part.trim_start_matches('/').to_string()
    } else {
        format!("{dir}/{path_part}")
    };
    (normalize(&percent_decode(&joined)), frag)
}

fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves() {
        assert_eq!(
            resolve("OEBPS/nav.xhtml", "c1.xhtml"),
            ("OEBPS/c1.xhtml".into(), None)
        );
        assert_eq!(
            resolve("OEBPS/text/nav.xhtml", "../img/a%20b.jpg#x"),
            ("OEBPS/img/a b.jpg".into(), Some("x".into()))
        );
        assert_eq!(
            resolve("a.xhtml", "#frag"),
            ("a.xhtml".into(), Some("frag".into()))
        );
        assert_eq!(resolve("content.opf", "t.xhtml"), ("t.xhtml".into(), None));
        assert_eq!(
            resolve("a/b.xhtml", "%E4%B8%AD.xhtml"),
            ("a/中.xhtml".into(), None)
        );
        assert_eq!(resolve("a/b.xhtml", "bad%zz%"), ("a/bad%zz%".into(), None));
    }
}
