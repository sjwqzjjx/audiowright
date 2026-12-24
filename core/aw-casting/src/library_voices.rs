// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 从声音库给角色配声音。审核时的试听和应用时的写入用同一套规则，听到的就是配上的。
//!
//! 按戏份从多到少逐个挑“不合适程度”最低的声音：性别不符最不能接受，其次是年龄差两档以上；
//! 在此之内优先没用过的声音，并避开听起来与已用声音相近的。属性未知的声音（用户自己的克隆）
//! 不当作不符，只是略逊于确定合适的。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use aw_project::{AgeGroup, Gender, VoiceCandidate};

/// 声音库里一个可以分配的声音。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryVoice {
    pub id: String,
    pub gender: Gender,
    pub age: AgeGroup,
    /// 声音的语言与书一致。
    pub native: bool,
    /// 更适合旁白、说书或逗趣，不优先配给角色。
    pub off_role: bool,
    /// 听起来相近的声音 id。
    pub similar: Vec<String>,
}

const GENDER_MISMATCH: u32 = 200;
/// 年龄差两档起，每多一档的代价。高于复用一次，免得老人用上童声。
const AGE_FAR: u32 = 30;
const REUSE: u32 = 20;
const FOREIGN: u32 = 15;
const GENDER_UNKNOWN: u32 = 10;
const SOUNDS_ALIKE: u32 = 8;
const AGE_NEAR: u32 = 6;
const AGE_UNKNOWN: u32 = 3;
const OFF_ROLE: u32 = 2;

/// 返回 (角色 id, 声音 id)，只含 `voice_id` 为空的角色。旁白的声音不分给角色，除非库里只有它。
pub fn assign_library_voices(
    roles: &[VoiceCandidate],
    voices: &[LibraryVoice],
    narrator: Option<&str>,
) -> Vec<(i64, String)> {
    let pool: Vec<&LibraryVoice> = voices
        .iter()
        .filter(|v| voices.len() == 1 || Some(v.id.as_str()) != narrator)
        .collect();
    let alike = alike(voices);
    let mut usage = HashMap::<&str, u32>::new();
    // 与旁白或已用声音相近的声音。
    let mut near = HashSet::<&str>::new();
    near.extend(narrator.and_then(|id| alike.get(id)).into_iter().flatten());
    for id in roles.iter().filter_map(|r| r.voice_id.as_deref()) {
        *usage.entry(id).or_default() += 1;
        near.extend(alike.get(id).into_iter().flatten());
    }
    let mut todo: Vec<_> = roles.iter().filter(|r| r.voice_id.is_none()).collect();
    todo.sort_by_key(|r| Reverse(r.line_count));
    let mut result = Vec::new();
    for role in todo {
        let best = pool
            .iter()
            .min_by_key(|v| fit(role, v) + crowding(&v.id, &usage, &near));
        if let Some(voice) = best {
            *usage.entry(&voice.id).or_default() += 1;
            near.extend(alike.get(voice.id.as_str()).into_iter().flatten());
            result.push((role.id, voice.id.clone()));
        }
    }
    result
}

/// 声音与角色本身的不合适程度。
fn fit(role: &VoiceCandidate, voice: &LibraryVoice) -> u32 {
    let gender = match (role.gender, voice.gender) {
        (Gender::Unknown, _) => 0,
        (_, Gender::Unknown) => GENDER_UNKNOWN,
        (a, b) if a == b => 0,
        _ => GENDER_MISMATCH,
    };
    let age = match (role.age, voice.age) {
        // 不知道年龄的多半是成年人，别给他童声或老人声。
        (AgeGroup::Unknown, AgeGroup::Child | AgeGroup::Elder) => AGE_NEAR,
        (AgeGroup::Unknown, _) => 0,
        (_, AgeGroup::Unknown) => AGE_UNKNOWN,
        (a, b) => match u32::from(a.rank().abs_diff(b.rank())) {
            0 => 0,
            gap => AGE_NEAR + AGE_FAR * (gap - 1),
        },
    };
    let foreign = if voice.native { 0 } else { FOREIGN };
    let off_role = if voice.off_role { OFF_ROLE } else { 0 };
    gender + age + foreign + off_role
}

/// 相近关系，双向都算。
fn alike(voices: &[LibraryVoice]) -> HashMap<&str, Vec<&str>> {
    let mut result = HashMap::<&str, Vec<&str>>::new();
    for v in voices {
        for other in &v.similar {
            result.entry(&v.id).or_default().push(other);
            result.entry(other).or_default().push(&v.id);
        }
    }
    result
}

/// 与本书已用声音重复或相近的程度。
fn crowding(id: &str, usage: &HashMap<&str, u32>, near: &HashSet<&str>) -> u32 {
    let reuse = usage.get(id).copied().unwrap_or_default();
    REUSE * reuse + if near.contains(id) { SOUNDS_ALIKE } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: i64, gender: Gender, age: AgeGroup, line_count: u32) -> VoiceCandidate {
        VoiceCandidate {
            id,
            name: format!("角色{id}"),
            gender,
            age,
            line_count,
            voice_id: None,
        }
    }

    fn voice(id: &str, gender: Gender, age: AgeGroup) -> LibraryVoice {
        LibraryVoice {
            id: id.into(),
            gender,
            age,
            native: true,
            off_role: false,
            similar: vec![],
        }
    }

    fn pick(roles: &[VoiceCandidate], voices: &[LibraryVoice]) -> HashMap<i64, String> {
        assign_library_voices(roles, voices, None)
            .into_iter()
            .collect()
    }

    #[test]
    fn matches_gender_and_age() {
        let voices = [
            voice("童", Gender::Male, AgeGroup::Child),
            voice("少女", Gender::Female, AgeGroup::Young),
            voice("青年", Gender::Male, AgeGroup::Young),
            voice("婆婆", Gender::Female, AgeGroup::Elder),
            voice("老汉", Gender::Male, AgeGroup::Elder),
        ];
        let got = pick(
            &[
                role(1, Gender::Male, AgeGroup::Elder, 9),
                role(2, Gender::Female, AgeGroup::Young, 8),
                role(3, Gender::Male, AgeGroup::Child, 7),
                role(4, Gender::Female, AgeGroup::Elder, 6),
                role(5, Gender::Male, AgeGroup::Young, 5),
            ],
            &voices,
        );
        assert_eq!(
            [1, 2, 3, 4, 5].map(|i| got[&i].as_str()),
            ["老汉", "少女", "童", "婆婆", "青年"]
        );
    }

    /// 同性别的声音不够时宁可复用，也不换成异性或年龄差很远的。
    #[test]
    fn shares_a_fitting_voice_before_using_a_wrong_one() {
        let voices = [
            voice("女", Gender::Female, AgeGroup::Young),
            voice("童", Gender::Male, AgeGroup::Child),
            voice("老", Gender::Male, AgeGroup::Elder),
        ];
        let roles = [1, 2].map(|i| role(i, Gender::Male, AgeGroup::Elder, 5));
        let got = pick(&roles, &voices);
        assert_eq!([&got[&1], &got[&2]], ["老", "老"]);
    }

    #[test]
    fn avoids_voices_that_sound_alike() {
        let mut a = voice("a", Gender::Male, AgeGroup::Adult);
        a.similar = vec!["b".into()];
        let voices = [
            a,
            voice("b", Gender::Male, AgeGroup::Adult),
            voice("c", Gender::Male, AgeGroup::Adult),
        ];
        let roles = [1, 2, 3].map(|i| role(i, Gender::Male, AgeGroup::Adult, 9));
        let got = pick(&roles, &voices);
        assert_eq!([&got[&1], &got[&2], &got[&3]], ["a", "c", "b"]);
        // 与旁白相近的也往后排。
        let near = assign_library_voices(&roles[..1], &voices, Some("a"));
        assert_eq!(near, [(1, "c".to_string())]);
    }

    /// 用户自己的声音没有性别年龄：按次序轮流用，不会因此落空。
    #[test]
    fn voices_without_attributes_are_spread_evenly() {
        let voices = ["甲", "乙"].map(|i| voice(i, Gender::Unknown, AgeGroup::Unknown));
        let roles = [1, 2, 3].map(|i| role(i, Gender::Female, AgeGroup::Young, 9 - i as u32));
        let got = pick(&roles, &voices);
        assert_eq!([&got[&1], &got[&2], &got[&3]], ["甲", "乙", "甲"]);
    }

    #[test]
    fn leads_choose_first_and_prefer_role_voices() {
        let mut storyteller = voice("说书", Gender::Male, AgeGroup::Adult);
        storyteller.off_role = true;
        let voices = [storyteller, voice("男主", Gender::Male, AgeGroup::Adult)];
        let got = pick(
            &[
                role(1, Gender::Male, AgeGroup::Adult, 1),
                role(2, Gender::Male, AgeGroup::Adult, 50),
            ],
            &voices,
        );
        assert_eq!([&got[&2], &got[&1]], ["男主", "说书"]);
    }

    #[test]
    fn keeps_bound_roles_and_leaves_the_narrator_voice_alone() {
        let voices = ["旁白", "x", "y"].map(|i| voice(i, Gender::Male, AgeGroup::Adult));
        let mut bound = role(1, Gender::Male, AgeGroup::Adult, 9);
        bound.voice_id = Some("x".into());
        let free = role(2, Gender::Male, AgeGroup::Adult, 3);
        let got = assign_library_voices(&[bound, free.clone()], &voices, Some("旁白"));
        assert_eq!(got, [(2, "y".to_string())]);
        let only = assign_library_voices(std::slice::from_ref(&free), &voices[..1], Some("旁白"));
        assert_eq!(only, [(2, "旁白".to_string())]);
        assert!(assign_library_voices(&[free], &[], None).is_empty());
    }
}
