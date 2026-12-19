// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 规范化黄金样例：`tests/golden/{zh,en}.tsv`，一行“输入⇥期望”。失败时列出全部不符的行。

use aw_text::{Lang, Lexicon, normalize};

fn run(file: &str, lang: Lang, min_cases: usize) {
    let path = format!("{}/tests/golden/{file}", env!("CARGO_MANIFEST_DIR"));
    let content = std::fs::read_to_string(&path).expect("读取黄金样例");
    let lexicon = Lexicon::empty();
    let mut cases = 0;
    let mut failures = Vec::new();
    for (no, line) in content.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let (input, expected) = line.split_once('\t').expect("每行必须有一个制表符");
        cases += 1;
        let got = normalize(input, lang, &lexicon);
        if got != expected {
            failures.push(format!(
                "{}: {input:?} → {got:?}，期望 {expected:?}",
                no + 1
            ));
        }
    }
    assert!(
        cases >= min_cases,
        "{file} 只有 {cases} 条，至少要 {min_cases} 条"
    );
    assert!(
        failures.is_empty(),
        "{} 条不符：\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn golden_zh() {
    run("zh.tsv", Lang::Zh, 150);
}

#[test]
fn golden_en() {
    run("en.tsv", Lang::En, 100);
}

#[test]
fn inline_lexicon() {
    assert_eq!(
        normalize("去[[重庆|chóng qìng]]", Lang::Zh, &Lexicon::empty()),
        "去chóng qìng"
    );
}

#[test]
fn book_lexicon_longest_first() {
    let lex = Lexicon::new(vec![
        ("长".to_string(), "zhǎng".to_string()),
        ("长安".to_string(), "cháng ān".to_string()),
    ]);
    assert_eq!(normalize("长安的长官", Lang::Zh, &lex), "cháng ān的zhǎng官");
}

#[test]
fn lexicon_before_numbers() {
    let lex = Lexicon::new(vec![("3号".to_string(), "三号线".to_string())]);
    assert_eq!(normalize("坐3号", Lang::Zh, &lex), "坐三号线");
}

#[test]
fn lexicon_matches_terms() {
    let lex = Lexicon::new(vec![("重庆".to_string(), "崇庆".to_string())]);
    assert!(lex.matches("我在重庆"));
    assert!(!lex.matches("我在成都"));
}
