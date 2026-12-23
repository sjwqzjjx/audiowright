// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 超长段落（整章一行、没有句号）的分句要是线性的，不能卡住建项目。

use std::time::{Duration, Instant};

use aw_text::{Lang, MAX_EN_WORDS, MAX_ZH_CHARS, segment_paragraph, split_sentences};

/// 发布构建的绝对上限（调试构建慢一个数量级，只检查增长倍数）。
/// 开发机约 0.1 秒，GitHub 托管机器忙时超过 0.2 秒，留足余量；复杂度退化由增长倍数拦。
const RELEASE_BUDGET: Duration = Duration::from_secs(1);

fn time(f: impl FnOnce()) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}

/// 规模放大 4 倍，用时增长不到 8 倍（平方复杂度是 16 倍）；发布构建另有绝对上限。
fn assert_linear(make: impl Fn(usize) -> String, n: usize, lang: Lang) {
    let small = make(n / 4);
    let big = make(n);
    let t_small = time(|| drop(segment_paragraph(&small, lang)));
    let t_big = time(|| drop(segment_paragraph(&big, lang)));
    assert!(
        t_big < t_small * 8 + Duration::from_millis(20),
        "不是线性：{t_small:?} → {t_big:?}"
    );
    if !cfg!(debug_assertions) {
        assert!(t_big < RELEASE_BUDGET, "用时 {t_big:?}");
    }
}

fn strip_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn zh_commas(chars: usize) -> String {
    "这是一段没有句号的很长的文字，".repeat(chars / 15)
}

fn en_commas(words: usize) -> String {
    "alpha beta gamma delta epsilon, ".repeat(words / 5)
}

fn zh_halfwidth(chars: usize) -> String {
    "他走到门口,看了一眼外面的天色.".repeat(chars / 15)
}

#[test]
fn zh_200k_chars_commas_only_is_fast() {
    assert_linear(zh_commas, 200_000, Lang::Zh);
    let text = zh_commas(200_000);
    let (segs, _) = segment_paragraph(&text, Lang::Zh);
    assert!(segs.iter().all(|s| s.text.chars().count() <= MAX_ZH_CHARS));
    let joined: String = segs.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(strip_ws(&joined), strip_ws(&text));
}

#[test]
fn en_200k_words_commas_only_is_fast() {
    assert_linear(en_commas, 200_000, Lang::En);
    let (segs, _) = segment_paragraph(&en_commas(200_000), Lang::En);
    assert!(
        segs.iter()
            .all(|s| s.text.split_whitespace().count() <= MAX_EN_WORDS)
    );
}

#[test]
fn zh_halfwidth_period_between_cjk_breaks() {
    assert_eq!(
        split_sentences("他走了.她来了,又走了.", Lang::Zh),
        vec!["他走了.", "她来了,又走了."]
    );
    // 后面是右引号也断；后面是空格加汉字、数字、英文缩写都不断
    assert_eq!(
        split_sentences("他说“走了.”她笑了.", Lang::Zh),
        vec!["他说“走了.”", "她笑了."]
    );
    assert_eq!(
        split_sentences("Dr. 王来了，价格3.5元，Dr.王也来了。", Lang::Zh),
        vec!["Dr. 王来了，价格3.5元，Dr.王也来了。"]
    );
}

#[test]
fn zh_450k_halfwidth_single_line_is_fast() {
    assert_linear(zh_halfwidth, 450_000, Lang::Zh);
    let (segs, _) = segment_paragraph(&zh_halfwidth(450_000), Lang::Zh);
    assert_eq!(segs.len(), 450_000 / 15);
}
