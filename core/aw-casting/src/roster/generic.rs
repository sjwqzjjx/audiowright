// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 泛称：代词、亲属称谓、按年龄性别的称呼、匿名人群。同一个词在不同场合指不同的人，
//! 只在当场有效，不能当全书别名，也不能凭它把两个人并成一个。
//! 某本书特有的职务（如“执法者”）不在这里，要看全书用法才能判断。

use aw_project::{AgeGroup, Gender};

use super::normalize_name;

/// 没有身份的占位称呼。
const ANONYMOUS: &[&str] = &[
    "匿名",
    "无名",
    "無名",
    "陌生人",
    "匿名者",
    "说话人",
    "說話人",
    "speaker",
    "anonymous",
    "stranger",
    "unnamed",
];

/// 代词、亲属称谓和当面称呼（规范化后的写法，英文不含空格）。
const RELATIONAL: &[&str] = &[
    "他",
    "她",
    "我",
    "你",
    "师父",
    "師父",
    "老师",
    "老師",
    "大王",
    "老板",
    "老闆",
    "夫人",
    "大人",
    "先生",
    "父亲",
    "父親",
    "母亲",
    "母親",
    "哥哥",
    "姐姐",
    "妹妹",
    "弟弟",
    "老爷",
    "老爺",
    "he",
    "she",
    "i",
    "you",
    "hiswife",
    "herhusband",
    "hermother",
    "herfather",
    "hisfather",
    "hismother",
    "mydear",
    "theman",
    "thewoman",
    "sister",
    "brother",
    "sir",
    "师傅",
    "師傅",
    "父王",
    "师兄",
    "師兄",
    "师弟",
    "師弟",
    "师姐",
    "師姐",
    "掌柜",
    "掌櫃",
    "爸",
    "妈",
    "媽",
    "妈妈",
    "媽媽",
    "爸爸",
    "husband",
    "wife",
    "mywife",
    "myhusband",
    "theking",
    "master",
];

/// 按年龄性别的称呼和匿名人群。
const GENERIC: &[&str] = &[
    "少年",
    "少女",
    "青年",
    "男人",
    "女人",
    "男子",
    "女子",
    "男孩",
    "女孩",
    "小男孩",
    "小女孩",
    "男生",
    "女生",
    "小孩",
    "孩子",
    "孩童",
    "年轻人",
    "年輕人",
    "年轻男子",
    "年輕男子",
    "年轻女子",
    "年輕女子",
    "年轻男人",
    "年轻女人",
    "中年人",
    "中年男人",
    "中年男子",
    "中年女人",
    "中年女子",
    "中年妇女",
    "中年婦女",
    "老人",
    "老者",
    "老头",
    "老頭",
    "老汉",
    "老漢",
    "老太太",
    "老妇",
    "老婦",
    "老妇人",
    "老婦人",
    "妇人",
    "婦人",
    "姑娘",
    "小姑娘",
    "小伙子",
    "小夥子",
    "大叔",
    "大妈",
    "大媽",
    "大爷",
    "大爺",
    "大娘",
    "大婶",
    "大嬸",
    "阿姨",
    "汉子",
    "漢子",
    "大汉",
    "大漢",
    "壮汉",
    "壯漢",
    "黑衣人",
    "蒙面人",
    "来人",
    "來人",
    "那人",
    "有人",
    "众人",
    "眾人",
    "路人",
    "行人",
    "村民",
    "士兵",
    "守卫",
    "守衛",
    "侍卫",
    "侍衛",
    "护卫",
    "護衛",
    "卫兵",
    "衛兵",
    "官兵",
];

/// 英文同类称呼，前面可以有 the。
const GENERIC_EN: &[&str] = &[
    "boy",
    "girl",
    "man",
    "woman",
    "lady",
    "gentleman",
    "child",
    "oldman",
    "oldwoman",
    "oldlady",
    "oldgentleman",
    "youngman",
    "youngwoman",
    "younglady",
    "littleboy",
    "littlegirl",
    "soldier",
    "guard",
    "passerby",
    "villager",
    "stranger",
];

/// 去掉“〔章-批〕”后缀和“甲、1、A”这类编号，返回（称呼，去掉编号的称呼）。`key` 应已规范化。
pub(super) fn stem(key: &str) -> (&str, &str) {
    let label = key.split_once('〔').map_or(key, |(name, _)| name);
    let han = !label.starts_with(|c: char| c.is_ascii());
    let stem = label.trim_end_matches(|c: char| {
        c.is_ascii_digit()
            || (han && c.is_ascii_alphabetic())
            || "#一二三四五六七八九十甲乙丙丁".contains(c)
    });
    (label, stem)
}

/// 书里常用来称呼还没报名字的人的词，整理档案时用来找“先有称呼、后有名字”。
pub(crate) fn unnamed_words(lang: aw_text::Lang) -> Vec<&'static str> {
    match lang {
        aw_text::Lang::En => vec![
            "the boy",
            "the girl",
            "the man",
            "the woman",
            "the lady",
            "the gentleman",
            "the child",
            "the old man",
            "the old woman",
            "the young man",
            "the young woman",
            "the stranger",
        ],
        _ => GENERIC.to_vec(),
    }
}

/// 由称呼本身看得出的性别和年龄。
pub(crate) fn traits_of(word: &str) -> (Gender, AgeGroup) {
    let word = word.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| word.contains(k));
    let gender = if has(&[
        "女", "妇", "婦", "姑", "娘", "婆", "妪", "丫", "girl", "woman", "lady",
    ]) {
        Gender::Female
    } else if has(&[
        "男", "少年", "汉", "漢", "翁", "公子", "小伙", "大叔", "老头", "老頭", "boy", "man",
    ]) {
        Gender::Male
    } else {
        Gender::Unknown
    };
    let age = if has(&["孩", "童", "丫", "child", "boy", "girl"]) {
        AgeGroup::Child
    } else if has(&["少", "青年", "年轻", "年輕", "姑娘", "小伙", "young"]) {
        AgeGroup::Young
    } else if has(&["老", "old"]) {
        AgeGroup::Elder
    } else if has(&["中年", "大叔", "大汉", "大漢", "妇", "婦", "man", "lady"]) {
        AgeGroup::Adult
    } else {
        AgeGroup::Unknown
    };
    (gender, age)
}

/// `s` 可以带“〔章-批〕”区分后缀和“甲、1、A”这类编号。
pub(crate) fn is_contextual(s: &str) -> bool {
    let key = normalize_name(s);
    let (label, stem) = stem(&key);
    let english = stem.strip_prefix("the").unwrap_or(stem);
    RELATIONAL.contains(&label)
        || ANONYMOUS.contains(&stem)
        || GENERIC.contains(&stem)
        || GENERIC_EN.contains(&english)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_text::Lang;

    #[test]
    fn traits_come_from_the_word_itself() {
        use {AgeGroup as A, Gender as G};
        for (word, gender, age) in [
            ("少女", G::Female, A::Young),
            ("少年", G::Male, A::Young),
            ("中年男人", G::Male, A::Adult),
            ("老妇人", G::Female, A::Elder),
            ("士兵", G::Unknown, A::Unknown),
            ("the old man", G::Male, A::Elder),
            ("the woman", G::Female, A::Adult),
        ] {
            assert_eq!(traits_of(word), (gender, age), "{word}");
        }
    }

    /// 用来找“先有称呼、后有名字”的词，都只在当场有效，不能成为全书别名。
    #[test]
    fn every_unnamed_word_is_contextual() {
        for word in [Lang::Zh, Lang::En].into_iter().flat_map(unnamed_words) {
            assert!(is_contextual(word), "{word}");
        }
    }

    /// 编号、代号、牌名是具体的人；只认整个写法，“18号”里没有“8号”。
    #[test]
    fn numbered_labels_are_names_and_match_whole() {
        for name in ["8号", "十三号", "P5092", "梅花8", "6号裁判", "老K"] {
            assert!(!is_contextual(name), "{name}");
        }
        for (text, name, hit) in [
            ("8号眸中寒芒闪烁", "8号", true),
            ("18号回头", "8号", false),
            ("十三号回头", "三号", false),
            ("看向三号", "三号", true),
            ("红心10号称", "红心1", false),
            ("P5092点头", "P5", false),
        ] {
            assert_eq!(super::super::occurs(text, name), hit, "{text} {name}");
        }
    }
}
