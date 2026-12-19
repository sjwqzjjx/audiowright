// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 两步的提示词（中英文各一套）。台词在输入里标 D1…Dn，输出按位置对应、不写编号。

use aw_project::{AgeGroup, Gender};
use aw_text::Lang;

use crate::{Batch, LineKind, RosterEntry, RuleHint};

/// “未知”说话人在 enum 里的写法。
pub fn unknown_speaker(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Unknown",
        _ => "未知",
    }
}

/// 不能当角色名的保留名（规范化后比较）：“未知”说话人和旁白。
const RESERVED_NAMES: &[&str] = &["未知", "unknown", "旁白", "narrator", "叙述者"];

/// LLM 给出的角色名是否是保留名（这种角色丢弃，不进角色表）。
pub fn is_reserved_name(name: &str) -> bool {
    let n = crate::normalize_name(name);
    RESERVED_NAMES.iter().any(|r| crate::normalize_name(r) == n)
}

struct Texts {
    roster_system: &'static str,
    lines_system: &'static str,
    context: &'static str,
    batch: &'static str,
    narration: &'static str,
    hint: &'static str,
    pronoun_male: &'static str,
    pronoun_female: &'static str,
    known: &'static str,
    none: &'static str,
    speakers: &'static str,
    aliases: &'static str,
}

const ZH: Texts = Texts {
    roster_system: "你是有声书的选角助手。阅读下面的小说片段，列出【本批】里开口说话的角色（已知角色也要列出）。\n\
要求：\n\
1. name 照抄文中出现过的人名写法，人名优先；文中有全名就用全名；文中只用“姓+称谓”称呼他（如“史密斯先生”）时保留称谓，不要截短，也不要自己补全书里没用过的姓或名。不要用“他”“她”“我”“老板”这类代称当 name。已知角色必须沿用已知角色表里的 name。\n\
2. 每个开口的人都要列出，包括文中没提名字的人：文中没有名字、但你认得出原著时，用原著里的名字（第一人称叙述者“我”也一样）；否则用简短的称呼（如“老道士”）。\n\
3. aliases 列出文中对这个角色的其他称呼（昵称、头衔、亲属称谓、外文名等）。\n\
4. 只被提到、没有开口的人不要列。\n\
5. gender 取 male / female / unknown；age 取 child / young / adult / elder / unknown；description 用一句话（20 字以内）说明身份。\n\
6. 只判断说话人与人物属性，不改写、不续写、不总结原文。",
    lines_system: "你是有声书的选角助手。下面文本里的台词按 D1、D2…… 编号。请按顺序为每一句台词给出：\n\
- speaker：说这句话的人，必须从【说话人列表】里原样选一个名字；实在无法判断时选“未知”。\n\
- emotion：这句话的情绪；intensity：情绪强度（0–1）；confidence：你对 speaker 判断的把握（0–1）。\n\
输出 {\"lines\":[...]}，lines 的第 k 项对应 Dk，项数与台词数完全相同，不要写编号。\n\
判断说话人的要点：\n\
1. 引号前后紧挨着的“某某说 / 道 / 问”直接指明说话人；“他 / 她”要根据上下文落到具体的人。\n\
2. 没有标注的连续对话通常在两个人之间轮流。\n\
3. 台词里被称呼的人（如“妈，……”“老李！”）一般不是说话人自己。\n\
4. 一段旁白描写某人的动作或神态，紧接着的台词常是这个人说的。\n\
5. 引号里又套引号（“‘……’”）是有人在转述别人的话：说话人是正在讲述的那个人，不是被转述的人。\n\
6. 【规则线索】由简单规则得出，可能有误，仅供参考。\n\
只判断说话人与人物属性，不改写、不续写、不总结原文。",
    context: "【前文】",
    batch: "【本批】",
    narration: "旁白",
    hint: "规则线索",
    pronoun_male: "说话人是男性（他）",
    pronoun_female: "说话人是女性（她）",
    known: "【已知角色表】",
    none: "（无）",
    speakers: "【说话人列表】",
    aliases: "别名",
};

const EN: Texts = Texts {
    roster_system: "You are the casting assistant for an audiobook. Read the novel excerpt and list every character who SPEAKS in the [Batch] section (include known characters who speak).\n\
Rules:\n\
1. name: copy a proper name exactly as the text writes it, keeping any title the text uses with it (\"Mr. Wilson\", \"Monsieur Defarge\", \"Mrs. Heathcliff\"); if the text uses both a short and a fuller form, use the fuller one; never add surnames, first names or titles the text does not use (\"Jo\", not \"Jo March\"). Never use pronouns or descriptions (he, she, I, the man, his wife) as name. Known characters must keep the name from the known-character list.\n\
2. Every speaker must be listed, even one the excerpt never names. If the text gives no name but you recognize the original work, use the character's name from that work (this includes a first-person narrator \"I\"); otherwise use a short description such as \"the convict\".\n\
3. aliases: other ways the text refers to this character (nicknames, titles, relations).\n\
4. Do not list people who are only mentioned and never speak.\n\
5. gender: male / female / unknown; age: child / young / adult / elder / unknown; description: one short phrase about who they are.\n\
6. Only identify speakers and character attributes; never rewrite, continue or summarize the text.",
    lines_system: "You are the casting assistant for an audiobook. The dialogue lines below are numbered D1, D2, ... For each dialogue line, in order, give:\n\
- speaker: who says it, copied exactly from the [Speakers] list; choose \"Unknown\" only if it truly cannot be determined.\n\
- emotion; intensity (0-1); confidence: how sure you are about the speaker (0-1).\n\
Output {\"lines\":[...]} where item k corresponds to Dk; the number of items must equal the number of dialogue lines; do not write the numbers.\n\
How to decide the speaker:\n\
1. A speech tag right next to the quote (\"said X\", \"X asked\") names the speaker; resolve he/she to the specific person from context.\n\
2. Untagged consecutive lines usually alternate between two people.\n\
3. A person addressed inside the quote (\"My dear Mr. Bennet, ...\") is usually NOT the speaker.\n\
4. Narration describing someone's action right before or after a quote usually belongs to that speaker.\n\
5. A quote that contains a nested quote (“‘...’”) is someone retelling a conversation: the speaker is the person telling it, not the person being quoted.\n\
6. [Rule hint] comes from simple heuristics and may be wrong.\n\
Only identify speakers and character attributes; never rewrite, continue or summarize the text.",
    context: "[Earlier text]",
    batch: "[Batch]",
    narration: "Narration",
    hint: "Rule hint",
    pronoun_male: "speaker is male (he)",
    pronoun_female: "speaker is female (she)",
    known: "[Known characters]",
    none: "(none)",
    speakers: "[Speakers]",
    aliases: "aliases",
};

fn texts(lang: Lang) -> &'static Texts {
    match lang {
        Lang::En => &EN,
        _ => &ZH,
    }
}

fn describe(e: &RosterEntry, t: &Texts) -> String {
    let mut s = format!("- {}", e.name);
    let mut attrs = Vec::new();
    if !e.aliases.is_empty() {
        attrs.push(format!("{}: {}", t.aliases, e.aliases.join(" / ")));
    }
    if e.gender != Gender::Unknown {
        attrs.push(e.gender.as_str().to_string());
    }
    if e.age != AgeGroup::Unknown {
        attrs.push(e.age.as_str().to_string());
    }
    if !e.description.is_empty() {
        attrs.push(e.description.clone());
    }
    if !attrs.is_empty() {
        s.push_str(&format!("（{}）", attrs.join("；")));
    }
    s
}

fn hint_text(h: &RuleHint, t: &Texts) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(c) = &h.candidate {
        parts.push(c.clone());
    }
    match h.pronoun {
        Some(Gender::Male) => parts.push(t.pronoun_male.into()),
        Some(Gender::Female) => parts.push(t.pronoun_female.into()),
        _ => {}
    }
    (!parts.is_empty()).then(|| format!("（{}：{}）", t.hint, parts.join("，")))
}

/// 前文 + 本批，台词编号 D1…Dn。`hints` 与 `batch.lines` 等长。
pub fn render_batch(lang: Lang, batch: &Batch, hints: &[Option<RuleHint>]) -> String {
    let t = texts(lang);
    let mut out = String::new();
    if !batch.context.is_empty() {
        out.push_str(t.context);
        out.push('\n');
        for l in &batch.context {
            out.push_str(&format!("{}\n", l.text));
        }
        out.push('\n');
    }
    out.push_str(t.batch);
    out.push('\n');
    let mut d = 0;
    for (i, l) in batch.lines.iter().enumerate() {
        match l.kind {
            LineKind::Narration => out.push_str(&format!("[{}] {}\n", t.narration, l.text)),
            LineKind::Dialogue => {
                d += 1;
                let hint = hints
                    .get(i)
                    .and_then(|h| h.as_ref())
                    .and_then(|h| hint_text(h, t))
                    .unwrap_or_default();
                out.push_str(&format!("D{d}: {}{hint}\n", l.text));
            }
        }
    }
    out
}

/// 第 1 步：(system, user)。
pub fn roster_prompt(
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    known: &[&RosterEntry],
) -> (String, String) {
    let t = texts(lang);
    let known_text = if known.is_empty() {
        t.none.to_string()
    } else {
        known
            .iter()
            .map(|e| describe(e, t))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let user = format!(
        "{}\n{known_text}\n\n{}",
        t.known,
        render_batch(lang, batch, hints)
    );
    (t.roster_system.to_string(), user)
}

/// 第 2 步：(system, user)。`speakers` 是本批可选的角色（不含“未知”）。
pub fn lines_prompt(
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    speakers: &[&RosterEntry],
) -> (String, String) {
    let t = texts(lang);
    let mut list: Vec<String> = speakers.iter().map(|e| describe(e, t)).collect();
    list.push(format!("- {}", unknown_speaker(lang)));
    let user = format!(
        "{}\n{}\n\n{}\n{}",
        t.speakers,
        list.join("\n"),
        render_batch(lang, batch, hints),
        match lang {
            Lang::En => format!(
                "There are {} dialogue lines (D1-D{}).",
                batch.dialogue_count(),
                batch.dialogue_count()
            ),
            _ => format!(
                "共 {} 句台词（D1–D{}）。",
                batch.dialogue_count(),
                batch.dialogue_count()
            ),
        }
    );
    (t.lines_system.to_string(), user)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §11-7：两步提示词都要明确禁止改写原文。
    #[test]
    fn both_steps_forbid_rewriting_the_text() {
        let zh = "只判断说话人与人物属性，不改写、不续写、不总结原文";
        let en = "Only identify speakers and character attributes; never rewrite, continue or summarize the text";
        for system in [ZH.roster_system, ZH.lines_system] {
            assert!(
                system.contains(zh),
                "中文提示词缺少禁止改写的要求：{system}"
            );
        }
        for system in [EN.roster_system, EN.lines_system] {
            assert!(
                system.contains(en),
                "英文提示词缺少禁止改写的要求：{system}"
            );
        }
    }
}
