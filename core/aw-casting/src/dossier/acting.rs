// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按“像人一样行动”找称呼，不管它长什么样：编号（8号）、代号（P5092）、牌名（梅花8）、
//! 外号、封号、职务都算。
//! 分句开头的词后面紧跟着人的动作神态（点头、目光、沉声），又常作动作的对象（看向他、对他），
//! 才可能是人；“缓缓”“平静”这类词不会作对象。是不是角色由 AI 看原文定。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

/// 人的动作、神态和身体部位。
const CUES: &str = "说道|说着|说完|问道|开口|回答|沉声|低声|轻声|冷声|淡淡|冷冷|缓缓|点头|点了点头|点点头|摇头|摇了摇头|摇摇头|\
皱眉|皱起|眉头|眉毛|眉梢|一愣|愣住|愣了|怔住|怔了|冷笑|微笑|苦笑|笑了|笑道|笑着|大笑|咧嘴|嘴角|双眸|眼眸|眸中|眼中|\
眼神|目光|脸色|脸上|神情|神色|表情|瞪|瞥|看向|看着|看了|望着|望向|盯着|转头|回头|抬头|低头|扭头|转身|起身|站起|坐在|\
叹了|叹息|叹气|深吸|咬牙|沉默|沉吟|犹豫|思索|伸手|伸出|抬手|挥手|摆手|耸|的声音|心中|心里|闻言|见状|听到|想了想|\
无奈|惊讶|疑惑|诧异|不解|面无表情|走到|走上|走来|走进|\
說道|說著|說完|問道|開口|沉聲|低聲|輕聲|冷聲|緩緩|點頭|點了點頭|搖頭|搖了搖頭|皺眉|皺起|眉頭|臉色|臉上|笑著|\
看著|望著|盯著|轉頭|回頭|抬頭|低頭|轉身|起身|嘆了|嘆息|猶豫|的聲音|聞言|見狀|聽到|無奈|驚訝|詫異|走進|走來";
/// 后面接的是动作的对象。
const TOWARDS: &str = "看向|看着|望向|望着|盯着|瞪着|转向|走向|指着|告诉|跟着|对着|带着|拉着|扶着|\
看著|望著|盯著|瞪著|轉向|走向|指著|告訴|跟著|對著|帶著|拉著|扶著|\
对|對|向|和|跟|与|與|给|給|把|被|朝|让|讓|见|見|是|叫|问|問";
/// 称呼里不会有的字：遇到就说明截到了别的词。
const NOT_IN_A_NAME: &str = "的了是在说說道和也就都不又却卻着著过過很把被给給让讓向从從对對跟与與及或但而则則便还還再才只已曾将將会會能可要想看听聽问問\
笑走来來去到这這那哪什么麼吗嗎呢吧啊呀嘛没沒有我你您他她它其之所以为為因于於等些上下里裡外前后後左右时時候个個们們";

const MAX_CHARS: usize = 7;
const MIN_TIMES: u32 = 3;
const MIN_CUES: usize = 2;
/// 作对象的次数至少是作主语的三成。
const MIN_TARGET_SHARE: f32 = 0.3;
/// 含有另一个常见得多的称呼时（“庆缜平静”“结果陈伶”），多半多截了字。
const MUCH_RARER: u32 = 4;

const WORD: &str = r"[\p{Han}A-Za-z0-9０-９·]";

static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?:^|[，。！？；：…“”、\s])(?P<x>{WORD}{{2,{MAX_CHARS}}}?)的?(?P<cue>{CUES})"
    ))
    .expect("主语规则")
});
static TARGET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?:{TOWARDS})")).expect("对象规则"));

#[derive(Default)]
struct Acts {
    times: u32,
    cues: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Actors {
    subjects: HashMap<String, Acts>,
    targets: HashMap<String, u32>,
}

fn in_word(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '·'
        || ('０'..='９').contains(&c)
        || ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// 编号、代号、牌名：带数字或字母，不会是副词。
fn coded(name: &str) -> bool {
    name.chars()
        .any(|c| c.is_ascii_alphanumeric() || ('０'..='９').contains(&c))
}

impl Actors {
    pub fn add(&mut self, text: &str) {
        let mut at = 0;
        while let Some(caps) = SUBJECT.captures_at(text, at) {
            // 动作词后面可能紧接下一个分句，从称呼末尾接着找
            let x = caps.name("x").expect("必有主语");
            at = x.end();
            let name = x.as_str();
            if name.chars().any(|c| NOT_IN_A_NAME.contains(c)) {
                continue;
            }
            let acts = self.subjects.entry(name.to_owned()).or_default();
            acts.times += 1;
            if acts.cues.len() < MIN_CUES && !acts.cues.contains(&caps["cue"]) {
                acts.cues.insert(caps["cue"].to_owned());
            }
        }
        for m in TARGET.find_iter(text) {
            let rest = &text[m.end()..];
            let ends = rest
                .char_indices()
                .take(MAX_CHARS)
                .take_while(|(_, c)| in_word(*c) && !NOT_IN_A_NAME.contains(*c))
                .map(|(i, c)| i + c.len_utf8());
            for end in ends.skip(1) {
                match self.targets.get_mut(&rest[..end]) {
                    Some(n) => *n += 1,
                    None => {
                        self.targets.insert(rest[..end].to_owned(), 1);
                    }
                }
            }
        }
    }

    /// （称呼，作主语的次数）。
    pub fn finish(&self) -> Vec<(String, u32)> {
        let likely: HashMap<&str, u32> = self
            .subjects
            .iter()
            .filter(|(name, acts)| {
                let targets = self.targets.get(*name).copied().unwrap_or(0);
                acts.times >= MIN_TIMES
                    && acts.cues.len() >= MIN_CUES
                    && !crate::rules::only_manner(name)
                    && (coded(name)
                        || (targets >= 2 && targets as f32 >= acts.times as f32 * MIN_TARGET_SHARE))
            })
            .map(|(name, acts)| (name.as_str(), acts.times))
            .collect();
        let padded = |name: &str, times: u32| {
            let cuts: Vec<usize> = name
                .char_indices()
                .map(|(i, _)| i)
                .chain([name.len()])
                .collect();
            cuts.iter().enumerate().any(|(i, &a)| {
                cuts[i + 1..].iter().any(|&b| {
                    b - a < name.len()
                        && likely
                            .get(&name[a..b])
                            .is_some_and(|n| *n >= times * MUCH_RARER)
                })
            })
        };
        likely
            .iter()
            .filter(|(name, times)| !padded(name, **times))
            .map(|(name, times)| ((*name).to_owned(), *times))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        let mut actors = Actors::default();
        for line in text.lines() {
            actors.add(line);
        }
        let mut names: Vec<String> = actors.finish().into_iter().map(|f| f.0).collect();
        names.sort();
        names
    }

    fn scenes(name: &str) -> String {
        format!(
            "{name}点头。\n{name}的目光冷了下来。\n{name}沉声开口。\n众人看向{name}。\n他对{name}摆手。\n"
        )
    }

    #[test]
    fn any_kind_of_label_is_found_by_how_it_acts() {
        for name in [
            "8号",
            "十三号",
            "P5092",
            "梅花8",
            "6号裁判",
            "嬴覆",
            "极光君",
            "大忽悠",
            "老K",
            "影子",
            "布兰德",
        ] {
            assert_eq!(found(&scenes(name)), [name], "{name}");
        }
    }

    #[test]
    fn manner_words_places_and_padded_names_are_not() {
        let mut text = scenes("陈伶").repeat(5);
        // 副词和神态：在分句开头，后面也跟动作，但不作对象
        for word in ["缓缓", "突然", "最终"] {
            text.push_str(&format!("{word}点头。\n{word}抬头。\n{word}开口。\n").repeat(3));
        }
        // 多截的字
        text.push_str(
            "陈伶平静开口。\n陈伶平静点头。\n陈伶平静看着。\n他对陈伶平静点头。\n他和陈伶平静看着。\n",
        );
        // 地名：不会点头
        text.push_str(&"61号壁垒塌了。\n他走向61号壁垒。\n".repeat(5));
        assert_eq!(found(&text), ["陈伶"]);
    }
}
