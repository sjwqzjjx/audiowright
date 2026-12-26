// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 英文说话标签：`said Holmes.` / `Jo said,` / `Amy asked,` / `he asked`。
//! 名字是大写开头的名词短语（可带 Mr. Mrs. Dr. 等头衔，最多 3 个词）；he / she 只记代词线索；
//! `his wife`、`our strange visitor` 这类小写描述不当候选。

use std::sync::LazyLock;

use aw_project::Gender;
use regex::Regex;

use super::Tag;

pub const EN_SPEECH_VERBS: &[&str] = &[
    "cut in",
    "broke in",
    "went on",
    "chimed in",
    "called out",
    "said",
    "says",
    "asked",
    "asks",
    "replied",
    "returned",
    "answered",
    "cried",
    "exclaimed",
    "shouted",
    "whispered",
    "murmured",
    "muttered",
    "added",
    "continued",
    "called",
    "observed",
    "remarked",
    "repeated",
    "rejoined",
    "interrupted",
    "began",
    "retorted",
    "snapped",
    "demanded",
    "inquired",
    "enquired",
    "urged",
    "pleaded",
    "protested",
    "explained",
    "declared",
    "growled",
    "roared",
    "screamed",
    "sobbed",
    "suggested",
    "thought",
    "grumbled",
    "complained",
    "groaned",
    "gasped",
    "sneered",
    "stammered",
    "faltered",
    "ventured",
    "panted",
    "wailed",
    "chuckled",
    "giggled",
    "admitted",
    "agreed",
    "insisted",
    "responded",
    "mused",
    "ejaculated",
];

const TITLES: &str = r"(?:Mr|Mrs|Ms|Miss|Dr|Sir|Lady|Lord|Madam|Madame|Monsieur|Mademoiselle|Captain|Aunt|Uncle|Professor|Father|Mother)\.?";
/// 大写开头的冠词、物主词等：后面跟的是描述性称呼（The Count、His wife），不当候选。
const NOT_NAMES: &[&str] = &[
    "The", "A", "An", "His", "Her", "My", "Our", "Their", "Your", "This", "That", "It", "They",
    "We", "You", "Some", "One", "Each",
];
/// 名字前常见的小写形容词：`added little Amy` → Amy。
const NAME_ADJECTIVES: &str = r"(?:little|old|young|poor|dear|good|big|tall|kind)";
/// 小写的冠词、物主词开头的描述性主语：`returned the nephew`、`cried a cheerful voice`。
const DESCRIPTOR: &str = r"(?:the|a|an|his|her|their|my|our|your)(?:\s+[a-zA-Z'’\-]+){1,2}";
/// 后面可以直接跟听话的人的说话动词。
const TRANSITIVE: &str = "asked|asks|answered|told|interrupted|begged|urged|warned|assured";
/// 出现在候选短语里就说明匹配跨过了主语（`her and said`）。
const CONJUNCTIONS: &[&str] = &["and", "or", "but", "then", "as", "to", "that"];
/// 句首连接词：去掉后再看（Then Meg said → Meg）。
const LEADING_FILLERS: &[&str] = &[
    "Then", "But", "And", "So", "Yet", "Now", "Here", "There", "At", "Still",
];

fn verbs() -> String {
    EN_SPEECH_VERBS
        .iter()
        .map(|v| regex::escape(v))
        .collect::<Vec<_>>()
        .join("|")
}

fn name_pattern() -> String {
    // 后面可以带编号（Agent 47、P5092），单个字母也可以是名字（K said）
    let word = r"(?:[A-Z][a-zA-Z'’\-]+(?:\s+\d{1,4})?|[A-Z]{1,3}-?\d{1,5}|[B-HJ-Z])";
    format!(
        r"(?:[\p{{Han}}]{{2,5}}|{TITLES}\s+{word}(?:\s+{word})?|{word}(?:\s+{word}){{0,2}}|{DESCRIPTOR}|he|she|He|She|I)"
    )
}

/// `said X` / `X said` 出现在旁白开头。
static AFTER: LazyLock<Regex> = LazyLock::new(|| {
    let (v, n) = (verbs(), name_pattern());
    Regex::new(&format!(
        r"^(?:(?:{v})\s+(?:{NAME_ADJECTIVES}\s+)?(?P<x1>{n})\b|(?P<x2>{n})\s+(?:(?:turned|nodded|paused|smiled) and )?(?:{v})\b)"
    ))
    .expect("英文标签正则")
});

/// `She asked Miles Reed,`：动词后面的人是听话的人，前面的才是说话人。
static TO_LISTENER: LazyLock<Regex> = LazyLock::new(|| {
    let n = name_pattern();
    Regex::new(&format!(
        r"(?:^|[\s,;.])(?P<x1>{n})\s+(?:[a-z]+ly\s+)?(?:{TRANSITIVE})\s+(?:{NAME_ADJECTIVES}\s+)?(?:{n}|him|her|them|me|us)\s*[,:]?\s*$"
    ))
    .expect("英文标签正则")
});

/// `He turned to the window and asked Mary,`：主语离得远，动词后面的仍是听话的人。
static AND_ASKED: LazyLock<Regex> = LazyLock::new(|| {
    let n = name_pattern();
    Regex::new(&format!(
        r"\s(?:and|then|but)\s+(?:[a-z]+ly\s+)?(?:{TRANSITIVE})\s+(?:{NAME_ADJECTIVES}\s+)?(?:{n}|him|her|them|me|us)\s*[,:]?\s*$"
    ))
    .expect("英文标签正则")
});

/// `X said,` / `said X:` 出现在旁白末尾（引号前）。`X said` 后面可以跟副词，
/// 或跟最多 6 个小写词的短语再以逗号 / 冒号收尾（`Meg said in an altered tone,`）。
static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    let (v, n) = (verbs(), name_pattern());
    Regex::new(&format!(
        r"(?:^|[\s,;.])(?:(?P<x1>{n})\s+(?:(?:turned|nodded|paused|smiled) and )?(?:{v})(?:(?:\s+[a-z]+ly)?\s*[,:]?|(?:\s+[a-z][a-z'’\-]*){{1,6}}\s*[,:])|(?:{v})\s+(?:{NAME_ADJECTIVES}\s+)?(?P<x2>{n})\s*[,:]?)\s*$"
    ))
    .expect("英文标签正则")
});

pub fn tag_after(text: &str) -> Tag {
    capture(&AFTER, text.trim().trim_start_matches([',', '—', ' ']))
}

pub fn tag_before(text: &str) -> Tag {
    let text = text.trim();
    if let Some(caps) = TO_LISTENER.captures(text) {
        match capture(&TO_LISTENER, text) {
            // I asked Holmes：没有名字可提，但也不能把听话的人当成说话人
            Tag::None if caps["x1"].split_whitespace().any(|w| w == "I") => {
                return Tag::Described;
            }
            // Then asked Holmes：是倒装，往下找
            Tag::None => {}
            tag => return tag,
        }
    }
    if AND_ASKED.is_match(text) {
        return Tag::Described;
    }
    capture(&BEFORE, text)
}

fn capture(re: &Regex, text: &str) -> Tag {
    let Some(caps) = re.captures(text) else {
        return Tag::None;
    };
    if caps
        .get(0)
        .is_some_and(|m| text[m.end()..].trim_start().starts_with("nothing"))
    {
        return Tag::Described;
    }
    let Some(x) = caps.name("x1").or_else(|| caps.name("x2")) else {
        return Tag::None;
    };
    classify(x.as_str())
}

fn classify(x: &str) -> Tag {
    match x {
        "he" | "He" => return Tag::Pronoun(Gender::Male),
        "she" | "She" => return Tag::Pronoun(Gender::Female),
        "I" => return Tag::None,
        _ => {}
    }
    let words: Vec<&str> = x
        .split_whitespace()
        .skip_while(|w| LEADING_FILLERS.contains(w))
        .collect();
    match words.first() {
        None => Tag::None,
        // `looked at her and said`：“her and” 不是主语
        Some(_) if words.iter().any(|w| CONJUNCTIONS.contains(w)) => Tag::None,
        // The Count、the nephew、a cheerful voice：有人在说话，但不是名字
        Some(first) if is_determiner(first) => Tag::Described,
        // Scrooge's nephew：所有格后面是描述，不是名字
        Some(_) if words.iter().any(|w| w.ends_with("'s") || w.ends_with("’s")) => Tag::Described,
        Some(_) => classify_words(&words),
    }
}

fn is_determiner(word: &str) -> bool {
    NOT_NAMES.iter().any(|n| n.eq_ignore_ascii_case(word))
}

fn classify_words(words: &[&str]) -> Tag {
    match words {
        ["he" | "He"] => Tag::Pronoun(Gender::Male),
        ["she" | "She"] => Tag::Pronoun(Gender::Female),
        ["I"] => Tag::None,
        _ => Tag::Name(words.join(" ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_and_before() {
        assert_eq!(tag_after("said he."), Tag::Pronoun(Gender::Male));
        assert_eq!(
            tag_after("murmured Holmes, settling down."),
            Tag::Name("Holmes".into())
        );
        assert_eq!(tag_after("returned she;"), Tag::Pronoun(Gender::Female));
        assert_eq!(
            tag_before("Then Meg said quietly,"),
            Tag::Name("Meg".into())
        );
        assert_eq!(tag_before("He looked at her and said,"), Tag::None);
        // 动词后面的人在听，不在说
        assert_eq!(
            tag_before("Nora stood at the window. She asked Miles Reed,"),
            Tag::Pronoun(Gender::Female)
        );
        for (text, name) in [
            ("said Number Six.", "Number Six"),
            ("said Agent 47.", "Agent 47"),
            ("K said quietly.", "K"),
            ("P5092 answered.", "P5092"),
        ] {
            assert_eq!(tag_after(text), Tag::Name(name.into()), "{text}");
        }
        assert_eq!(tag_before("I asked Holmes,"), Tag::Described);
        assert_eq!(
            tag_before("He turned to the window and asked Mary,"),
            Tag::Described
        );
        assert_eq!(
            tag_before("At last Nora told her,"),
            Tag::Name("Nora".into())
        );
        assert_eq!(tag_before("Then asked Holmes,"), Tag::Name("Holmes".into()));
        assert_eq!(
            tag_after("Mr. Bennet replied that he had not."),
            Tag::Name("Mr. Bennet".into())
        );
    }
}
