// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 旁白里加引号的词（“这场‘演出’”、写着“禁止攀爬”四个字）：不是谁在说话，应随旁白一起念。
//! 宁可漏认：拿不准时仍当台词。

const OPENERS: &[char] = &['“', '「', '『', '‘', '"', '\''];
const CLOSERS: &[char] = &['”', '」', '』', '’', '"', '\''];
/// 词的长度上限（中文按字，英文按词）。
const MAX_CHARS: usize = 12;
const MAX_WORDS: usize = 4;
/// 引号前几个字里有这些字，多半真有人出声（“喊了‘救命’”“叫了一声‘爹’”）。
const VOICED: &[char] = &[
    '说', '說', '道', '问', '問', '喊', '叫', '答', '骂', '罵', '吼', '嚷', '念', '唤', '喚', '哼',
    '叹', '嘆', '笑', '声', '聲', '应', '應', '回', '唱', '嘀', '咕', '嘟', '囔', '吐', '蹦', '呼',
    '喝', '语', '語', '斥', '口', '句', '嚎', '嘶', '咆', '哮', '挤', '擠', '迸',
];
const VOICED_SPAN: usize = 5;
const EN_VOICED: &[&str] = &[
    "say",
    "said",
    "says",
    "saying",
    "ask",
    "asked",
    "asks",
    "cry",
    "cried",
    "crying",
    "shout",
    "shouted",
    "whisper",
    "whispered",
    "murmured",
    "muttered",
    "answer",
    "answered",
    "reply",
    "replied",
    "yell",
    "yelled",
    "scream",
    "screamed",
    "add",
    "added",
    "called",
    "calling",
    "repeat",
    "repeated",
    "exclaimed",
    "mouthed",
    "sang",
    "went",
];

/// `quoted` 是带引号的一段，`before` / `after` 是同一段里紧挨着它的文字（没有时为空）。
pub fn is_mention(before: &str, quoted: &str, after: &str) -> bool {
    let whole = quoted
        .trim()
        .trim_end_matches(['。', '！', '？', '!', '?', '…', '.', ',']);
    // 被分句切开的半句台词没有成对的引号
    if !(whole.starts_with(OPENERS) && whole.ends_with(CLOSERS)) {
        return false;
    }
    let inner = whole.trim_end_matches(CLOSERS).trim_start_matches(OPENERS);
    if inner.is_empty()
        || !inner
            .chars()
            .all(|c| c.is_alphanumeric() || " -·'’".contains(c))
    {
        return false;
    }
    let (before, after) = (before.trim_end(), after.trim_start());
    if inner.is_ascii() && before.chars().next_back().is_none_or(|c| c.is_ascii()) {
        return english(before, inner);
    }
    if inner.chars().count() > MAX_CHARS {
        return false;
    }
    match before.chars().next_back() {
        // 段首：“陈伶”的身体在风中飘散
        None => after.starts_with('的'),
        // 句子没断就接引号，前面又没有人出声
        Some(c) => {
            // 并列的几个引号随第一个；看不到第一个时当台词
            if c == '、' {
                return listed(before);
            }
            c.is_alphanumeric()
                && !before
                    .chars()
                    .rev()
                    .take_while(|c| c.is_alphanumeric())
                    .take(VOICED_SPAN)
                    .any(|c| VOICED.contains(&c))
        }
    }
}

/// `……“旦”、`：顿号前的那个引号是不是也只是词。
fn listed(before: &str) -> bool {
    let before = before.trim_end_matches('、').trim_end();
    if !before.ends_with(CLOSERS) {
        return false;
    }
    before
        .rfind(OPENERS)
        .is_some_and(|i| is_mention(&before[..i], &before[i..], "、"))
}

/// `the "great" man`：小写开头的几个词，前面紧接单词且不是说话动词。
fn english(before: &str, inner: &str) -> bool {
    let last = before.rsplit(char::is_whitespace).next().unwrap_or("");
    inner.split_whitespace().count() <= MAX_WORDS
        && inner.starts_with(|c: char| c.is_ascii_lowercase())
        && last.ends_with(|c: char| c.is_ascii_alphabetic())
        && !EN_VOICED.contains(&last.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::is_mention;

    #[test]
    fn words_quoted_inside_narration() {
        for (before, quoted, after) in [
            ("既然这是一场", "“演出”", "，他就要提高期待值。"),
            ("塔门的铜牌写着", "“禁止攀爬”", "四个字。"),
            ("，竟然还是没能摆脱成为他", "“棋子”", "的命运？"),
            ("", "“陈伶”", "的身体在风中飘散"),
            ("最后一个", "“样”", "字还没说出口"),
            ("保险起见，条件是", "“圆满”。", ""),
            ("分为“生”、“旦”、", "“净”", "三类"),
            ("He was a", "\"great\"", "man."),
        ] {
            assert!(is_mention(before, quoted, after), "{before}{quoted}{after}");
        }
    }

    #[test]
    fn spoken_words_stay_dialogue() {
        for (before, quoted, after) in [
            ("他说：", "“好”", "，然后走了。"),
            ("他低声说", "“好”", "。"),
            ("他喊了", "“救命”", "，没人理。"),
            ("孩子叫了一声", "“爹”", "。"),
            ("他惊呼", "“不好”", "。"),
            ("他暴喝", "“住手”", "，"),
            ("他终于开口", "“算了”", "。"),
            ("他又补了一句", "“快点”", "。"),
            ("从嘴里挤出两个字", "“做梦”", "。"),
            ("他大喊“救命”、", "“快来人”", "。"),
            ("、", "“快来人”", "。"),
            ("", "“好”", "他点头。"),
            ("", "“走”", ""),
            ("他点点头，", "“好”", "。"),
            ("他推开门", "“走吧，快！”", "。"),
            ("他推开门", "“走！”", "然后跑了。"),
            ("“我们现在就", "走”", ""),
            ("She said", "'hi'", "and left."),
            ("She turned", "\"No\"", "and left."),
        ] {
            assert!(
                !is_mention(before, quoted, after),
                "{before}{quoted}{after}"
            );
        }
    }
}
