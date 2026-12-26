// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 中文说话标签：“林舟冷笑道：” / “萧寒说。”。只认“主语 + (副词) + 说话动词”恰好构成
//! 一个分句的情况，宁缺毋滥（错的候选比没有候选更误导 LLM）。

use std::sync::LazyLock;

use aw_project::Gender;
use regex::Regex;

use super::Tag;
use super::zh_words::{fold, only_manner, strip_manner};

/// 说话动词（长的在前：正则按书写顺序取第一个能匹配的分支）。
pub const ZH_SPEECH_VERBS: &[&str] = &[
    "问曰",
    "答应道",
    "大喊",
    "大叫",
    "大吼",
    "大骂",
    "大笑",
    "再问",
    "低喝道",
    "低吼道",
    "微微一笑道",
    "微微一笑",
    "微笑道",
    "轻笑道",
    "轻笑一声道",
    "大笑道",
    "苦笑道",
    "冷哼道",
    "嗤笑道",
    "哂笑道",
    "讪笑道",
    "反问道",
    "反问",
    "追问道",
    "追问",
    "质问道",
    "质问",
    "再问道",
    "怒吼道",
    "怒吼",
    "怒骂道",
    "怒喝道",
    "大喊道",
    "大吼道",
    "大叫道",
    "大骂道",
    "惊呼道",
    "惊叫道",
    "惊叹道",
    "感叹道",
    "赞叹道",
    "赞道",
    "吼道",
    "回应道",
    "紧接着说道",
    "冷笑一声道",
    "冷笑一聲道",
    "低聲說道",
    "輕聲說道",
    "輕聲道",
    "低聲道",
    "厲聲道",
    "笑著說",
    "說道",
    "問道",
    "應道",
    "歎道",
    "罵道",
    "開口道",
    "答曰",
    "問曰",
    "接着说",
    "接著說",
    "接话道",
    "接話道",
    "插话道",
    "插話道",
    "打断道",
    "打斷道",
    "說",
    "問",
    "曰",
    "笑着说道",
    "低声说道",
    "轻声说道",
    "冷笑道",
    "低声道",
    "轻声道",
    "沉声道",
    "厉声道",
    "柔声道",
    "笑着说",
    "笑着问",
    "开口道",
    "接口道",
    "插嘴道",
    "补充道",
    "回答道",
    "嘟囔道",
    "嘀咕道",
    "说道",
    "问道",
    "答道",
    "喝道",
    "叹道",
    "叫道",
    "喊道",
    "嚷道",
    "骂道",
    "笑道",
    "怒道",
    "哭道",
    "应道",
    "回道",
    "回答",
    "开口",
    "嘟囔",
    "嘀咕",
    "喊",
    "叫",
    "嚷",
    "吼",
    "骂",
    "说",
    "道",
    "问",
    "答",
];

/// 动词前可以有的副词。
const ADVERBS: &[&str] = &[
    "紧接着",
    "緊接著",
    "接着",
    "接著",
    "隨即",
    "随即",
    "低聲",
    "輕聲",
    "大聲",
    "連忙",
    "卻",
    "復",
    "乃",
    "遂",
    "冷冷地",
    "淡淡地",
    "慢慢地",
    "轻轻地",
    "低声",
    "轻声",
    "大声",
    "小声",
    "笑着",
    "急忙",
    "连忙",
    "忍不住",
    "沉声",
    "厉声",
    "柔声",
    "喃喃",
    "又",
    "也",
    "便",
    "就",
    "才",
    "却",
];

/// 不当候选名的主语。
const STOPWORDS: &[&str] = &[
    "众人",
    "大家",
    "对方",
    "两人",
    "二人",
    "有人",
    "那人",
    "这人",
    "老人",
    "男人",
    "女人",
    "姑娘",
    "少年",
    "少女",
    "孩子",
    "一人",
    "旁人",
    "众",
    "所有人",
];

const MALE: &[char] = &['他'];
const FEMALE: &[char] = &['她'];
/// 以这些字开头的主语是代词或指示词。
const PRONOUN_START: &[char] = &['他', '她', '我', '你', '它', '这', '那', '谁', '咱'];

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    let alt = |words: &[&str]| {
        words
            .iter()
            .map(|w| regex::escape(w))
            .collect::<Vec<_>>()
            .join("|")
    };
    Regex::new(&format!(
        r"^(?P<x>[\p{{Han}}A-Za-z0-9０-９·]{{1,6}}?)(?:{})?(?:{})(?:着|了一句|了)?$",
        alt(ADVERBS),
        alt(ZH_SPEECH_VERBS)
    ))
    .expect("说话标签正则")
});

const CLAUSE_BREAKS: &[char] = &[
    '。', '！', '？', '；', '…', '，', ',', '：', ':', '!', '?', ';',
];

/// 引号前紧邻旁白的最后一个分句。
pub fn tag_before(text: &str) -> Tag {
    let trimmed = text.trim().trim_end_matches(CLAUSE_BREAKS);
    let clause = trimmed.rsplit(CLAUSE_BREAKS).next().unwrap_or("");
    classify(clause.trim())
}

/// 引号后紧邻旁白的第一个分句。
pub fn tag_after(text: &str) -> Tag {
    let clause = text
        .trim()
        .trim_start_matches(['，', ',', '—'])
        .split(CLAUSE_BREAKS)
        .next()
        .unwrap_or("");
    classify(clause.trim())
}

fn classify(clause: &str) -> Tag {
    // 动作与说话动词有明确连接时才提名，避免把整个动作误当成名字。
    static ACTION_TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^((?:[\p{Han}]{2,4}|[A-Z][a-z]+))(?:抬起头|抬起頭|点点头|點點頭|摇摇头|搖搖頭|转身|轉身|回头|回頭|推了推眼镜|推了推眼鏡|头也不抬|頭也不抬)(?:地|又|笑着|低声|低聲|接着|接著)?(?:说|说话|说道|說|說道|道|问|問|答道)$"
    ).expect("动作接话标签正则")
    });
    let original = clause.strip_prefix("同桌").unwrap_or(clause);
    let folded = fold(original);
    let clause = folded.as_str();
    // 主语总在分句开头：在折叠后的文字上定长度，名字从原文里取。
    let named = |x: &str| subject(&original.chars().take(x.chars().count()).collect::<String>());
    if let Some(caps) = ACTION_TAG.captures(clause) {
        return named(strip_manner(&caps[1]));
    }
    let Some(caps) = TAG.captures(clause) else {
        return Tag::None;
    };
    let x = strip_manner(&caps["x"]);
    if only_manner(x) {
        return Tag::Described;
    }
    if [
        "对", "對", "向", "朝", "冲", "衝", "看着", "看著", "着", "著", "转身", "轉身", "离开",
        "離開", "走了", "听到", "聽到", "不是", "没有", "沒有", "没", "不肯", "知道", "打断",
        "打斷",
    ]
    .iter()
    .any(|word| x.contains(word))
        || x.ends_with(['的', '地', '了', '不', '未', '想'])
    {
        return Tag::Described;
    }
    named(x)
}

fn subject(x: &str) -> Tag {
    let Some(first) = x.chars().next() else {
        return Tag::None;
    };
    if PRONOUN_START.contains(&first) {
        return if MALE.contains(&first) {
            Tag::Pronoun(Gender::Male)
        } else if FEMALE.contains(&first) {
            Tag::Pronoun(Gender::Female)
        } else {
            Tag::None
        };
    }
    if x.chars().count() < 2 || STOPWORDS.contains(&x) || crate::roster::is_contextual(x) {
        return Tag::Described;
    }
    Tag::Name(x.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_and_adverbs() {
        assert_eq!(tag_before("林舟低声说："), Tag::Name("林舟".into()));
        assert_eq!(
            tag_after("苏晴笑着说，把杯子放下。"),
            Tag::Name("苏晴".into())
        );
        assert_eq!(tag_after("赵老师问。"), Tag::Name("赵老师".into()));
        assert_eq!(tag_after("8号低声说。"), Tag::Name("8号".into()));
        assert_eq!(tag_before("梅花8冷笑道："), Tag::Name("梅花8".into()));
        assert_eq!(tag_before("6号裁判问："), Tag::Name("6号裁判".into()));
        assert_eq!(tag_before("他说："), Tag::Pronoun(Gender::Male));
        assert_eq!(tag_after("转身就走。"), Tag::None);
    }
}
