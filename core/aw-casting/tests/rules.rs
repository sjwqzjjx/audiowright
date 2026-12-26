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
        note: None,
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

#[test]
fn interrupted_turns_vocatives_and_arrivals() {
    let lines = [
        l('D', 1, "“先别走，”"),
        l('N', 1, "林舟转身说道，"),
        l('D', 1, "“有件事。”"),
        l('D', 1, "“林舟，你等等！”"),
        l('N', 1, "一个陌生人推门进来。"),
        l('D', 1, "“别动。”"),
    ];
    assert_eq!(cand(&lines, Lang::Zh, 0).as_deref(), Some("林舟"));
    assert_eq!(cand(&lines, Lang::Zh, 2).as_deref(), Some("林舟"));
    assert_eq!(cand(&lines, Lang::Zh, 3), None);
    assert_eq!(cand(&lines, Lang::Zh, 5), None);
    for n in [
        "林舟对苏晴说：",
        "林舟转身。",
        "林舟没有说：",
        "大王曰：",
        "师父说：",
    ] {
        assert_eq!(
            cand(&[l('N', 1, n), l('D', 1, "“好。”")], Lang::Zh, 1),
            None,
            "{n}"
        );
    }
    let lines = [
        l('N', 1, "林舟说："),
        l('D', 1, "“等等。”"),
        l('D', 1, "“林舟，你来！”"),
    ];
    assert_eq!(cand(&lines, Lang::Zh, 2), None);
    let lines = [
        l('D', 1, "“走吧。”"),
        l('N', 1, "苏晴说："),
        l('D', 1, "“好。”"),
    ];
    assert_eq!(cand(&lines, Lang::Zh, 0), None);
    assert_eq!(cand(&lines, Lang::Zh, 2).as_deref(), Some("苏晴"));
}

#[test]
fn nomination_by_register() {
    // 自编难例只检查提名，不把未提名记成正确的归属。
    let groups = [
        (
            "现代口语",
            Lang::Zh,
            [
                ("林舟转身说道，", "林舟"),
                ("林舟点点头。", "林舟"),
                ("柳三娘低声问：", "柳三娘"),
                ("苏晴接着说：", "苏晴"),
            ],
        ),
        (
            "繁体文言",
            Lang::Zh,
            [
                ("玄清曰：", "玄清"),
                ("玄清遂問道：", "玄清"),
                ("蘇晴輕聲說道：", "蘇晴"),
                ("師父曰：", "玄清"),
            ],
        ),
        (
            "中英混排",
            Lang::En,
            [
                ("Kevin说道：", "Kevin"),
                ("林舟 said,", "林舟"),
                ("Jo turned and said,", "Jo"),
                ("his wife cried,", "Amy"),
            ],
        ),
    ];
    for (register, lang, tests) in groups {
        let mut nominated = 0;
        let mut correct = 0;
        for (tag, speaker) in tests {
            let lines = [l('N', 1, tag), l('D', 1, "“好。”")];
            if let Some(who) = cand(&lines, lang, 1) {
                nominated += 1;
                correct += usize::from(who == speaker);
                assert_eq!(who, speaker, "{tag}");
            }
        }
        println!(
            "{register} 提名 {nominated}/{}，正确 {correct}/{nominated}",
            tests.len()
        );
        assert_eq!(nominated, 3);
    }
}

#[test]
fn experiment_b_preserves_hard_cases_and_original_paragraphs() {
    use aw_casting::{eval::rebuild_lines, make_batches, render_batch};
    for (id, target, context) in [
        ("zh-07", 6, "钱呢"),
        ("zh-05", 13, "赵老师推了推眼镜"),
        ("zh-02", 11, "许棠抬起头"),
        ("zh-10", 14, "玄清放下茶盏"),
        ("en-02", 19, "replied Kitty"),
    ] {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixtures/casting");
        let raw = std::fs::read_to_string(root.join(format!("{id}.txt"))).unwrap();
        let gold: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(format!("{id}.gold.json"))).unwrap(),
        )
        .unwrap();
        let mut lines = rebuild_lines(&raw.lines().collect::<Vec<_>>());
        let lang = if id.starts_with("en") {
            Lang::En
        } else {
            Lang::Zh
        };
        if id == "en-02" {
            // 核对原著同段的 Kitty 后半句，单行夹具丢掉了此处段落信息。
            lines[19].para = lines[17].para;
        }
        let hints = rule_hints(&lines, lang);
        let mut total = 0;
        let mut proposed = 0;
        let mut correct = 0;
        for (i, h) in hints.iter().enumerate() {
            let Some(speaker) = gold["segments"][i]["speaker"].as_str() else {
                continue;
            };
            total += 1;
            if let Some(who) = h.as_ref().and_then(|h| h.candidate.as_deref()) {
                proposed += 1;
                if who == speaker {
                    correct += 1;
                }
            }
        }
        println!("{id} 提名 {proposed}/{total}，正确 {correct}/{proposed}");
        let b = make_batches(1, &lines, 40, 10).remove(0);
        let prompt = render_batch(lang, &b, &hints);
        assert!(
            prompt.contains(context) && prompt.contains(&lines[target].text),
            "{id}"
        );
        let candidate = hints[target].as_ref().unwrap().candidate.as_deref();
        if lang == Lang::En {
            assert_eq!(candidate, Some("Kitty"));
        } else {
            assert!(
                candidate.is_none() || candidate == gold["segments"][target]["speaker"].as_str(),
                "{id}"
            );
        }
    }
}

// —— 真书里大量出现的“名字 + 神态 + 说”：候选名只留名字 ——

#[test]
fn zh_manner_words_do_not_stick_to_the_name() {
    for (tag, want) in [
        ("陈伶平静说道：", "陈伶"),
        ("陈伶淡淡道：", "陈伶"),
        ("陈伶平静地说道：", "陈伶"),
        ("陈伶也平静说道：", "陈伶"),
        ("陈伶当即皱眉道：", "陈伶"),
        ("陈伶微微一笑道：", "陈伶"),
        ("任小粟反问道：", "任小粟"),
        ("任小粟好奇道：", "任小粟"),
        ("任小粟笑了笑说道：", "任小粟"),
        ("张小满乐呵呵说道：", "张小满"),
        ("白银之王悠悠开口：", "白银之王"),
        ("周迎雪撇撇嘴说道：", "周迎雪"),
        ("任小粟答应道：", "任小粟"),
        ("陈伶紧接着说道：", "陈伶"),
        ("白也平静说道：", "白也"),
        ("李秀才平静说道：", "李秀才"),
        ("韓蒙平靜說道：", "韓蒙"),
        ("陳伶反問道：", "陳伶"),
        ("陳伶震驚道：", "陳伶"),
        ("陳伶緊接著說道：", "陳伶"),
    ] {
        let lines = [l('N', 1, tag), l('D', 1, "“好。”")];
        assert_eq!(cand(&lines, Lang::Zh, 1).as_deref(), Some(want), "{tag}");
    }
}

#[test]
fn zh_manner_without_a_subject_is_not_a_name() {
    for tag in [
        "淡淡道：",
        "忍不住说道：",
        "还是说道：",
        "便好奇道：",
        "然后继续说道：",
        "有人疑惑道：",
        "男人淡淡道：",
    ] {
        let lines = [
            l('N', 1, tag),
            l('D', 1, "“好。”"),
            l('N', 1, "林舟说："),
            l('D', 1, "“走。”"),
        ];
        assert_eq!(cand(&lines, Lang::Zh, 1), None, "{tag}");
    }
    let lines = [l('N', 1, "他平静说道："), l('D', 1, "“好。”")];
    let h = rule_hints(&lines, Lang::Zh)[1].clone().unwrap();
    assert_eq!((h.candidate, h.pronoun), (None, Some(Gender::Male)));
}

/// 一段里两个人说话：后一个标签引向下一句，不能盖掉这句自己的标签。
#[test]
fn a_tag_leading_into_the_next_line_does_not_claim_the_previous_one() {
    for (lang, texts, who) in [
        (
            Lang::Zh,
            ["张三问：", "“你去吗？”", "李四笑道，", "“不去。”"],
            ["张三", "李四"],
        ),
        (
            Lang::En,
            [
                "Tom asked,",
                "\"Are you going?\"",
                "Mary said,",
                "\"No, I am not.\"",
            ],
            ["Tom", "Mary"],
        ),
    ] {
        let kinds = ['N', 'D', 'N', 'D'];
        let lines: Vec<Line> = kinds.iter().zip(texts).map(|(k, t)| l(*k, 1, t)).collect();
        assert_eq!(cand(&lines, lang, 1).as_deref(), Some(who[0]));
        assert_eq!(cand(&lines, lang, 3).as_deref(), Some(who[1]));
    }
    // 同一个人的话被标签隔开，照旧
    let lines = [
        l('D', 1, "“你来了，”"),
        l('N', 1, "林舟说，"),
        l('D', 1, "“坐吧。”"),
    ];
    assert_eq!(cand(&lines, Lang::Zh, 0).as_deref(), Some("林舟"));
    assert_eq!(cand(&lines, Lang::Zh, 2).as_deref(), Some("林舟"));
}
