// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! SRT 字幕：每句一条，时间是整个输出文件的时间轴。

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

fn timestamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// 序号从 1 起；文字里的空行会打断 SRT，所以换行都换成空格。
pub(crate) fn format_srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(i, c)| {
            let text = c.text.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                timestamp(c.start_ms),
                timestamp(c.end_ms),
                text
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_cues() {
        let cues = vec![
            Cue {
                start_ms: 1500,
                end_ms: 2300,
                text: "第一句。".into(),
            },
            Cue {
                start_ms: 3_723_004,
                end_ms: 3_725_000,
                text: "两\n\n行".into(),
            },
        ];
        assert_eq!(
            format_srt(&cues),
            "1\n00:00:01,500 --> 00:00:02,300\n第一句。\n\n\
             2\n01:02:03,004 --> 01:02:05,000\n两 行\n\n"
        );
    }
}
