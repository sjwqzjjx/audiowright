// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 段落里的标记语法。M1 只认 `[pause 400ms]`。

/// 停顿时长下限 / 上限（毫秒），超出时夹到边界并警告。
pub const PAUSE_MIN_MS: u32 = 50;
pub const PAUSE_MAX_MS: u32 = 10_000;

/// 标记解析出的一块：普通文字或停顿。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    /// 停顿毫秒数（已夹紧）和是否被夹紧过。
    Pause {
        ms: u32,
        clamped: bool,
    },
}

use std::sync::LazyLock;

use regex::Regex;

static PAUSE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\[pause\s+(\d{1,9})\s*ms\]").ok());

/// 把文字按 `[pause Nms]` 标记切开。不合法的标记原样当文字。
pub fn parse_pauses(text: &str) -> Vec<Piece> {
    let Some(re) = PAUSE_RE.as_ref() else {
        return vec![Piece::Text(text.to_string())];
    };
    let mut out = Vec::new();
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let (Some(whole), Some(num)) = (caps.get(0), caps.get(1)) else {
            continue;
        };
        if whole.start() > last {
            out.push(Piece::Text(text[last..whole.start()].to_string()));
        }
        let raw: u32 = num.as_str().parse().unwrap_or(PAUSE_MAX_MS);
        let ms = raw.clamp(PAUSE_MIN_MS, PAUSE_MAX_MS);
        out.push(Piece::Pause {
            ms,
            clamped: ms != raw,
        });
        last = whole.end();
    }
    if last < text.len() || out.is_empty() {
        out.push(Piece::Text(text[last..].to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text() {
        assert_eq!(parse_pauses("你好"), vec![Piece::Text("你好".into())]);
    }

    #[test]
    fn pause_in_middle() {
        assert_eq!(
            parse_pauses("甲。[pause 400ms]乙。"),
            vec![
                Piece::Text("甲。".into()),
                Piece::Pause {
                    ms: 400,
                    clamped: false
                },
                Piece::Text("乙。".into()),
            ]
        );
    }

    #[test]
    fn clamped_both_ends() {
        assert_eq!(
            parse_pauses("[pause 20000ms][PAUSE 10 ms]"),
            vec![
                Piece::Pause {
                    ms: PAUSE_MAX_MS,
                    clamped: true
                },
                Piece::Pause {
                    ms: PAUSE_MIN_MS,
                    clamped: true
                },
            ]
        );
    }

    #[test]
    fn malformed_marker_is_text() {
        assert_eq!(
            parse_pauses("[pause abc]"),
            vec![Piece::Text("[pause abc]".into())]
        );
    }
}
