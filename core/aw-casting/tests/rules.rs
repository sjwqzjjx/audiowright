// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 规则预标注：说话标签、段内继承、交替候选、台词单元分组。

use aw_casting::{HintSource, Line, LineKind, rule_hints};
use aw_project::Gender;
use aw_text::Lang;

fn l(kind: char, para: u32, text: &str) -> Line {
    Line {
        kind: if kind == 'D' {
            LineKind::Dialogue
        } else {
            LineKind::Narration
        },
        para,
        text: text.into(),
        segment_ids: vec![],
    }
}

fn cand(lines: &[Line], lang: Lang, i: usize) -> Option<String> {
    rule_hints(lines, lang)[i]
        .as_ref()
        .and_then(|h| h.candidate.clone())
}

#[test]
fn zh_tag_before() {
    let lines = [l('N', 1, "林舟冷笑道："), l('D', 1, "“你来了。”")];
    assert_eq!(cand(&lines, Lang::Zh, 1).as_deref(), Some("林舟"));
    let h = rule_hints(&lines, Lang::Zh)[1].clone().unwrap();
    assert_eq!(h.source, Some(HintSource::TagBefore));
    assert!(rule_hints(&lines, Lang::Zh)[0].is_none(), "旁白没有线索");
}

#[test]
fn zh_tag_after() {
    let lines = [l('D', 1, "“走吧。”"), l('N', 1, "萧寒说。")];
    assert_eq!(cand(&lines, Lang::Zh, 0).as_deref(), Some("萧寒"));
    let lines = [
        l('D', 1, "“走吧。”"),
        l('N', 1, "柳三娘低声道，转身进了后厨。"),
    ];
    assert_eq!(cand(&lines, Lang::Zh, 0).as_deref(), Some("柳三娘"));
}

#[test]
fn zh_stopword() {
    let lines = [l('N', 1, "他说："), l('D', 1, "“好。”")];
    assert_eq!(cand(&lines, Lang::Zh, 1), None);
    let lines = [l('N', 1, "她冷笑道："), l('D', 1, "“好。”")];
    let h = rule_hints(&lines, Lang::Zh)[1].clone().unwrap();
    assert_eq!(h.candidate, None);
    assert_eq!(h.pronoun, Some(Gender::Female));
    let lines = [l('N', 1, "众人说："), l('D', 1, "“好。”")];
    assert_eq!(cand(&lines, Lang::Zh, 1), None);
    // 动作描写不是说话标签
    let lines = [l('N', 1, "王秀兰回头冲屋里喊，"), l('D', 1, "“老李！”")];
    assert_eq!(cand(&lines, Lang::Zh, 1), None);
}

#[test]
fn en_said_x() {
    let lines = [l('D', 1, "“Pray take a seat,”"), l('N', 1, "said Holmes.")];
    assert_eq!(cand(&lines, Lang::En, 0).as_deref(), Some("Holmes"));
    let lines = [
        l('D', 1, "“I promise,”"),
        l('N', 1, "said Mr. Bennet dryly."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0).as_deref(), Some("Mr. Bennet"));
    // 小写描述性称呼不当候选
    let lines = [
        l('D', 1, "“But it is,”"),
        l('N', 1, "cried his wife, impatiently."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0), None);
    let lines = [
        l('D', 1, "“Then I must begin,”"),
        l('N', 1, "continued our strange visitor."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0), None);
}

#[test]
fn en_x_said() {
    let lines = [l('D', 1, "“Go.”"), l('N', 1, "Jo said, laughing.")];
    assert_eq!(cand(&lines, Lang::En, 0).as_deref(), Some("Jo"));
    let lines = [l('N', 1, "Amy asked,"), l('D', 1, "“Why?”")];
    assert_eq!(cand(&lines, Lang::En, 1).as_deref(), Some("Amy"));
    // 句首的 The 不是名字
    let lines = [l('D', 1, "“Go.”"), l('N', 1, "The Count said nothing.")];
    assert_eq!(cand(&lines, Lang::En, 0), None);
}

#[test]
fn en_pronoun() {
    let lines = [
        l('D', 1, "“You had my note?”"),
        l('N', 1, "he asked with a deep harsh voice."),
    ];
    let h = rule_hints(&lines, Lang::En)[0].clone().unwrap();
    assert_eq!(h.candidate, None);
    assert_eq!(h.pronoun, Some(Gender::Male));
}

#[test]
fn paragraph_inherit() {
    let lines = [
        l('D', 1, "“My dear,”"),
        l('N', 1, "said Mrs. Bennet to him one day,"),
        l('D', 1, "“have you heard?”"),
    ];
    let hints = rule_hints(&lines, Lang::En);
    assert_eq!(
        hints[0].as_ref().unwrap().candidate.as_deref(),
        Some("Mrs. Bennet")
    );
    let h2 = hints[2].as_ref().unwrap();
    assert_eq!(h2.candidate.as_deref(), Some("Mrs. Bennet"));
    assert_eq!(h2.source, Some(HintSource::ParagraphInherit));
}

#[test]
fn alternation() {
    let lines = [
        l('D', 1, "“Is he married?”"),
        l('N', 1, "said Mr. Bennet."),
        l('D', 2, "“Oh, single!”"),
        l('N', 2, "said Mrs. Bennet."),
        l('D', 3, "“How so?”"),
        l('D', 4, "“You know.”"),
    ];
    let hints = rule_hints(&lines, Lang::En);
    let h4 = hints[4].as_ref().unwrap();
    assert_eq!(h4.candidate.as_deref(), Some("Mr. Bennet"));
    assert_eq!(h4.source, Some(HintSource::Alternation));
    assert!(h4.strength < 0.5);
    assert_eq!(
        hints[5].as_ref().unwrap().candidate.as_deref(),
        Some("Mrs. Bennet")
    );
}
