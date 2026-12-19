// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 引号切分：把一段文字切成旁白 / 对话片段。

use crate::SegmentKind;

/// 弯引号和直角引号的左右对。
const PAIRS: &[(char, char)] = &[('“', '”'), ('「', '」'), ('『', '』'), ('‘', '’')];

/// 对话片段之后紧跟、并进对话的句末标点。
const TRAILING: &[char] = &['。', '！', '？', '!', '?', '…'];

/// 把一段文字切成旁白 / 对话片段，片段去掉首尾空白，不含空片段。
/// 只认最外层引号；引号内的引号不再切。没闭合的引号算到段尾。
/// 直引号 `'` 两侧都是字母或数字时是撇号（`don't`），不算引号。
pub fn split_quotes(text: &str) -> Vec<(SegmentKind, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        let Some(close) = opener_close(&chars, i) else {
            i += 1;
            continue;
        };
        push(&mut out, SegmentKind::Narration, &chars[start..i]);
        let mut end = find_close(&chars, i + 1, close).map_or(chars.len(), |c| c + 1);
        while end < chars.len() && TRAILING.contains(&chars[end]) {
            end += 1;
        }
        push(&mut out, SegmentKind::Dialogue, &chars[i..end]);
        start = end;
        i = end;
    }
    push(&mut out, SegmentKind::Narration, &chars[start..]);
    out
}

/// `i` 处是左引号时返回它对应的右引号。
fn opener_close(chars: &[char], i: usize) -> Option<char> {
    let c = chars[i];
    if let Some((_, close)) = PAIRS.iter().find(|(open, _)| *open == c) {
        // ‘ 前面紧跟字母时多半是排版成弯撇号的 don‘t，不当引号
        if c == '‘' && is_word(chars, i.checked_sub(1)) {
            return None;
        }
        return Some(*close);
    }
    match c {
        '"' => Some('"'),
        '\'' if !is_word(chars, i.checked_sub(1)) && is_word(chars, Some(i + 1)) => Some('\''),
        _ => None,
    }
}

fn find_close(chars: &[char], from: usize, close: char) -> Option<usize> {
    (from..chars.len()).find(|&j| is_close(chars, j, close))
}

/// 单引号的右引号后面不能紧跟字母（排除 don't、it’s 里的撇号）。
fn is_close(chars: &[char], j: usize, close: char) -> bool {
    chars[j] == close && (!matches!(close, '\'' | '’') || !is_word(chars, Some(j + 1)))
}

fn is_word(chars: &[char], i: Option<usize>) -> bool {
    i.and_then(|i| chars.get(i))
        .is_some_and(|c| c.is_alphanumeric())
}

fn push(out: &mut Vec<(SegmentKind, String)>, kind: SegmentKind, chars: &[char]) {
    let s: String = chars.iter().collect();
    let t = s.trim();
    if !t.is_empty() {
        out.push((kind, t.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SegmentKind::{Dialogue as D, Narration as N};

    fn q(text: &str) -> Vec<(SegmentKind, String)> {
        split_quotes(text)
    }

    fn v(items: &[(SegmentKind, &str)]) -> Vec<(SegmentKind, String)> {
        items.iter().map(|(k, s)| (*k, (*s).to_string())).collect()
    }

    #[test]
    fn quote_basic() {
        assert_eq!(
            q("他说：“你好。”然后走了。"),
            v(&[(N, "他说："), (D, "“你好。”"), (N, "然后走了。")])
        );
    }

    #[test]
    fn corner_brackets_and_nesting() {
        assert_eq!(
            q("她道「他说『走』了」。"),
            v(&[(N, "她道"), (D, "「他说『走』了」。")])
        );
    }

    #[test]
    fn straight_double_quotes() {
        assert_eq!(
            q("He said, \"Go now.\" Then he left."),
            v(&[(N, "He said,"), (D, "\"Go now.\""), (N, "Then he left.")])
        );
    }

    #[test]
    fn unbalanced_quotes() {
        assert_eq!(q("他说：“没完"), v(&[(N, "他说："), (D, "“没完")]));
        assert_eq!(q("只有右”引号"), v(&[(N, "只有右”引号")]));
    }

    #[test]
    fn apostrophe_not_quote() {
        assert_eq!(
            q("I don't know, it's Tom's."),
            v(&[(N, "I don't know, it's Tom's.")])
        );
        assert_eq!(
            q("She said 'hi' and don't."),
            v(&[(N, "She said"), (D, "'hi'"), (N, "and don't.")])
        );
    }
}
