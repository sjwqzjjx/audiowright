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
fn no_alternation_guess() {
    // 交替推断在评测集里几乎全错，模型又会照抄提示：没有标签的台词不给候选，轮流说话交给 LLM 判断
    let lines = [
        l('D', 1, "“Is he married?”"),
        l('N', 1, "said Mr. Bennet."),
        l('D', 2, "“Oh, single!”"),
        l('N', 2, "said Mrs. Bennet."),
        l('D', 3, "“How so?”"),
        l('D', 4, "“You know.”"),
    ];
    let hints = rule_hints(&lines, Lang::En);
    assert_eq!(hints[4].as_ref().unwrap().candidate, None);
    assert_eq!(hints[5].as_ref().unwrap().candidate, None);
}

// —— 英文规则修正（评测集 en-03 / en-06 暴露的错误提示）——

#[test]
fn en_more_speech_verbs_and_adjective_before_name() {
    let lines = [
        l(
            'D',
            1,
            "“Christmas won’t be Christmas without any presents,”",
        ),
        l('N', 1, "grumbled Jo, lying on the rug."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0).as_deref(), Some("Jo"));
    let lines = [
        l('D', 1, "“I don’t think it’s fair,”"),
        l('N', 1, "added little Amy, with an injured sniff."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0).as_deref(), Some("Amy"));
}

#[test]
fn en_tag_before_with_trailing_phrase() {
    let lines = [
        l(
            'N',
            1,
            "Nobody spoke for a minute; then Meg said in an altered tone,",
        ),
        l(
            'D',
            1,
            "“You know the reason Mother proposed not having any presents.”",
        ),
    ];
    assert_eq!(cand(&lines, Lang::En, 1).as_deref(), Some("Meg"));
}

#[test]
fn en_possessive_is_not_a_name() {
    let lines = [
        l('D', 1, "\"Christmas a humbug, uncle!\""),
        l('N', 1, "said Scrooge's nephew."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0), None);
}

#[test]
fn en_descriptive_subject_gives_no_candidate() {
    let lines = [
        l('D', 3, "\"Come, then,\""),
        l('N', 3, "returned the nephew gaily."),
    ];
    assert_eq!(cand(&lines, Lang::En, 0), None);
    let lines = [l('N', 1, "He looked at her and said,"), l('D', 1, "“No.”")];
    assert_eq!(cand(&lines, Lang::En, 1), None);
}
