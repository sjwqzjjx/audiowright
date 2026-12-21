// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 声音目录与自动分配（设计 §3.5）。
//!
//! 主要角色（台词 ≥ 3，按台词数降序）逐个挑：同性别里与已分配声音（含旁白）“距离”最大、
//! 与角色年龄段最贴近、母语与书一致的声音；次要角色按性别共用一个路人声音。
//! Ruling：主要角色不拿异性声音——同性别的声音用完后并入路人池；角色年龄段参与打分（设计只写了
//! 声音之间的距离，不看角色年龄会把老人配成少年音）。

use std::collections::HashSet;

use aw_project::{AgeGroup, Gender, VoiceCandidate};
use aw_text::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceEngineKind {
    Local,
    Volc,
}

/// 一个可选的声音。`languages` 第一个是母语，其余是能说的语言。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceInfo {
    pub id: &'static str,
    pub engine: VoiceEngineKind,
    pub display_name: &'static str,
    pub gender: Gender,
    pub age: AgeGroup,
    pub languages: &'static [&'static str],
    pub style: &'static str,
    /// 能不能按情绪合成（设计 §11-8）：本机 CustomVoice 都能；火山只有多情感音色能。
    pub supports_emotion: bool,
}

const fn local(
    id: &'static str,
    display_name: &'static str,
    gender: Gender,
    age: AgeGroup,
    languages: &'static [&'static str],
    style: &'static str,
) -> VoiceInfo {
    VoiceInfo {
        id,
        engine: VoiceEngineKind::Local,
        display_name,
        gender,
        age,
        languages,
        style,
        supports_emotion: true,
    }
}

/// Qwen3-TTS CustomVoice 内置的 9 个音色（元数据按模型卡的音色说明整理；都能跨语言说中英文）。
static BUILTIN: &[VoiceInfo] = &[
    local(
        "qwen3:vivian",
        "Vivian",
        Gender::Female,
        AgeGroup::Young,
        &["zh", "en"],
        "明亮",
    ),
    local(
        "qwen3:serena",
        "Serena",
        Gender::Female,
        AgeGroup::Adult,
        &["zh", "en"],
        "温柔",
    ),
    local(
        "qwen3:uncle_fu",
        "Uncle Fu",
        Gender::Male,
        AgeGroup::Elder,
        &["zh", "en"],
        "醇厚",
    ),
    local(
        "qwen3:dylan",
        "Dylan",
        Gender::Male,
        AgeGroup::Young,
        &["zh", "en"],
        "北京腔",
    ),
    local(
        "qwen3:eric",
        "Eric",
        Gender::Male,
        AgeGroup::Adult,
        &["zh", "en"],
        "川味",
    ),
    local(
        "qwen3:ryan",
        "Ryan",
        Gender::Male,
        AgeGroup::Adult,
        &["en", "zh"],
        "有活力",
    ),
    local(
        "qwen3:aiden",
        "Aiden",
        Gender::Male,
        AgeGroup::Young,
        &["en", "zh"],
        "阳光",
    ),
    local(
        "qwen3:ono_anna",
        "Ono Anna",
        Gender::Female,
        AgeGroup::Young,
        &["ja", "zh", "en"],
        "俏皮",
    ),
    local(
        "qwen3:sohee",
        "Sohee",
        Gender::Female,
        AgeGroup::Adult,
        &["ko", "zh", "en"],
        "温暖",
    ),
];

pub fn builtin_voices() -> &'static [VoiceInfo] {
    BUILTIN
}

const fn volc(
    emotional: bool,
    id: &'static str,
    display_name: &'static str,
    gender: Gender,
    age: AgeGroup,
    languages: &'static [&'static str],
    style: &'static str,
) -> VoiceInfo {
    VoiceInfo {
        id,
        engine: VoiceEngineKind::Volc,
        display_name,
        gender,
        age,
        languages,
        style,
        supports_emotion: emotional,
    }
}

/// 火山引擎（豆包语音合成）常用音色。id = `volc:` + 接口的 voice_type。
/// 按公开音色列表整理，**未经真实接口验证**；除 BV001 / BV002 外，用之前要在火山控制台开通。
static VOLC: &[VoiceInfo] = &[
    volc(
        false,
        "volc:BV001_streaming",
        "通用女声",
        Gender::Female,
        AgeGroup::Adult,
        &["zh"],
        "通用",
    ),
    volc(
        false,
        "volc:BV002_streaming",
        "通用男声",
        Gender::Male,
        AgeGroup::Adult,
        &["zh"],
        "通用",
    ),
    volc(
        true,
        "volc:BV700_streaming",
        "灿灿",
        Gender::Female,
        AgeGroup::Young,
        &["zh", "en"],
        "多情感",
    ),
    volc(
        true,
        "volc:BV701_streaming",
        "擎苍",
        Gender::Male,
        AgeGroup::Adult,
        &["zh"],
        "有声阅读",
    ),
    volc(
        false,
        "volc:BV406_streaming",
        "梓梓",
        Gender::Female,
        AgeGroup::Young,
        &["zh"],
        "自然",
    ),
    volc(
        false,
        "volc:BV407_streaming",
        "燃燃",
        Gender::Male,
        AgeGroup::Young,
        &["zh"],
        "自然",
    ),
    volc(
        false,
        "volc:BV102_streaming",
        "儒雅青年",
        Gender::Male,
        AgeGroup::Young,
        &["zh"],
        "儒雅",
    ),
    volc(
        false,
        "volc:BV503_streaming",
        "Ariana",
        Gender::Female,
        AgeGroup::Young,
        &["en"],
        "活力",
    ),
    volc(
        false,
        "volc:BV504_streaming",
        "Jackson",
        Gender::Male,
        AgeGroup::Young,
        &["en"],
        "活力",
    ),
];

pub fn volc_voices() -> &'static [VoiceInfo] {
    VOLC
}

/// 完整声音目录：本机内置音色在前，火山音色在后。
pub fn voice_catalog() -> &'static [VoiceInfo] {
    static ALL: std::sync::OnceLock<Vec<VoiceInfo>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| BUILTIN.iter().chain(VOLC).cloned().collect())
}

/// 列表用的目录：“只用本机”时不含火山音色。
pub fn catalog_for(local_only: bool) -> &'static [VoiceInfo] {
    if local_only { BUILTIN } else { voice_catalog() }
}

/// 这个火山声音是否支持情绪参数（多情感音色）。其余音色不传情绪，改情绪也不重做。
pub fn volc_supports_emotion(voice_id: &str) -> bool {
    VOLC.iter().any(|v| v.id == voice_id && v.supports_emotion)
}

/// 声音能不能按情绪合成：目录里有就按目录；不在目录里的本机声音（`qwen3:`）当作能，其余不能。
pub fn voice_supports_emotion(voice_id: &str) -> bool {
    voice_catalog()
        .iter()
        .find(|v| v.id == voice_id)
        .map_or(voice_id.starts_with("qwen3:"), |v| v.supports_emotion)
}

/// 台词数低于这个数的是次要角色。
pub const MINOR_LINE_COUNT: u32 = 3;
const AGE_FIT_WEIGHT: f32 = 1.5;
const NATIVE_BONUS: f32 = 0.5;

pub struct AssignContext<'a> {
    pub lang: Lang,
    /// 书的默认声音（旁白）：不分给角色。
    pub narrator_voice: Option<&'a str>,
    /// 只用本机：只从本机声音里分配。
    pub local_only: bool,
    pub catalog: &'a [VoiceInfo],
}

fn distance(a: &VoiceInfo, b: &VoiceInfo) -> f32 {
    let age = f32::from(a.age.rank().abs_diff(b.age.rank()));
    let style = if a.style == b.style { 0.0 } else { 1.0 };
    let gender = if a.gender == b.gender { 0.0 } else { 2.0 };
    age + style + gender
}

/// 目录里可以分给角色的声音：会书的语言、符合“只用本机”、不是旁白的声音。
fn eligible<'a>(ctx: &'a AssignContext<'a>) -> impl Iterator<Item = &'a VoiceInfo> + 'a {
    let code = ctx.lang.as_code();
    ctx.catalog
        .iter()
        .filter(move |v| v.languages.contains(&code))
        .filter(|v| !ctx.local_only || v.engine == VoiceEngineKind::Local)
        .filter(|v| Some(v.id) != ctx.narrator_voice)
}

fn native(v: &VoiceInfo, lang: Lang) -> bool {
    v.languages.first() == Some(&lang.as_code())
}

/// 返回 (角色 id, 声音 id)，只含 `voice_id` 为空的角色。
pub fn assign_voices(chars: &[VoiceCandidate], ctx: &AssignContext<'_>) -> Vec<(i64, String)> {
    let used: HashSet<&str> = chars.iter().filter_map(|c| c.voice_id.as_deref()).collect();
    let find = |id: &str| ctx.catalog.iter().find(|v| v.id == id);
    let mut assigned: Vec<&VoiceInfo> = ctx
        .narrator_voice
        .into_iter()
        .chain(used.iter().copied())
        .filter_map(find)
        .collect();
    let mut free: Vec<&VoiceInfo> = eligible(ctx).filter(|v| !used.contains(v.id)).collect();
    let mut todo: Vec<&VoiceCandidate> = chars.iter().filter(|c| c.voice_id.is_none()).collect();
    todo.sort_by_key(|c| std::cmp::Reverse(c.line_count));

    let minors: Vec<&VoiceCandidate> = todo
        .iter()
        .copied()
        .filter(|c| c.line_count < MINOR_LINE_COUNT)
        .collect();
    let pool_male = reserve_pool(&mut free, &minors, Gender::Male, ctx.lang);
    let pool_female = reserve_pool(&mut free, &minors, Gender::Female, ctx.lang);

    let mut out = Vec::new();
    let mut overflow: Vec<&VoiceCandidate> = Vec::new();
    for c in todo
        .iter()
        .copied()
        .filter(|c| c.line_count >= MINOR_LINE_COUNT)
    {
        match pick_main(&free, &assigned, c, ctx.lang) {
            Some(i) => {
                let v = free.remove(i);
                assigned.push(v);
                out.push((c.id, v.id.to_string()));
            }
            None => overflow.push(c),
        }
    }
    for c in minors.iter().copied().chain(overflow) {
        let gender = match c.gender {
            Gender::Unknown => majority_gender(&minors),
            g => g,
        };
        let (same_pool, other_pool) = match gender {
            Gender::Female => (pool_female, pool_male),
            _ => (pool_male, pool_female),
        };
        // 先同性别（路人池 → 已分给别人的 → 空闲 → 目录里合格的），都没有才用异性
        let voice = same_pool
            .or_else(|| last_assigned(&out, ctx.catalog, gender))
            .or_else(|| free.iter().copied().find(|v| v.gender == gender))
            .or_else(|| eligible(ctx).find(|v| v.gender == gender))
            .or(other_pool)
            .or_else(|| free.first().copied())
            .or_else(|| eligible(ctx).next());
        if let Some(v) = voice {
            out.push((c.id, v.id.to_string()));
        }
    }
    out
}

/// 有这个性别的次要角色、且同性别空闲声音不少于 2 个时，留一个做路人声音：
/// 优先母语不是书的语言的（把母语声音留给主角），其次目录里靠后的。
fn reserve_pool<'a>(
    free: &mut Vec<&'a VoiceInfo>,
    minors: &[&VoiceCandidate],
    gender: Gender,
    lang: Lang,
) -> Option<&'a VoiceInfo> {
    let wanted = minors.iter().any(|c| match c.gender {
        Gender::Unknown => majority_gender(minors) == gender,
        g => g == gender,
    });
    let same: Vec<usize> = (0..free.len())
        .filter(|&i| free[i].gender == gender)
        .collect();
    if !wanted || same.len() < 2 {
        return None;
    }
    let pick = same
        .iter()
        .copied()
        .rev()
        .find(|&i| !native(free[i], lang))
        .or_else(|| same.last().copied())?;
    Some(free.remove(pick))
}

/// 次要角色里已知性别最多的；一样多或都未知时取男性。
fn majority_gender(minors: &[&VoiceCandidate]) -> Gender {
    let f = minors.iter().filter(|c| c.gender == Gender::Female).count();
    let m = minors.iter().filter(|c| c.gender == Gender::Male).count();
    if f > m { Gender::Female } else { Gender::Male }
}

/// 同性别（性别未知时取空闲最多的性别）里得分最高的空闲声音；同分取目录靠前的。
fn pick_main(
    free: &[&VoiceInfo],
    assigned: &[&VoiceInfo],
    c: &VoiceCandidate,
    lang: Lang,
) -> Option<usize> {
    let gender = match c.gender {
        Gender::Unknown => {
            let f = free.iter().filter(|v| v.gender == Gender::Female).count();
            let m = free.iter().filter(|v| v.gender == Gender::Male).count();
            if f > m { Gender::Female } else { Gender::Male }
        }
        g => g,
    };
    let score = |v: &VoiceInfo| {
        let diversity = assigned
            .iter()
            .map(|a| distance(v, a))
            .fold(f32::INFINITY, f32::min);
        let diversity = if diversity.is_finite() {
            diversity
        } else {
            0.0
        };
        let fit = match c.age {
            AgeGroup::Unknown => 0.0,
            age => f32::from(age.rank().abs_diff(v.age.rank())),
        };
        diversity - AGE_FIT_WEIGHT * fit + if native(v, lang) { NATIVE_BONUS } else { 0.0 }
    };
    let mut best: Option<(usize, f32)> = None;
    for (i, v) in free.iter().enumerate().filter(|(_, v)| v.gender == gender) {
        let s = score(v);
        if best.is_none_or(|(_, b)| s > b) {
            best = Some((i, s));
        }
    }
    best.map(|(i, _)| i)
}

/// 已分给同性别主要角色的最后一个声音（台词最少的那个）。
fn last_assigned<'a>(
    out: &[(i64, String)],
    catalog: &'a [VoiceInfo],
    gender: Gender,
) -> Option<&'a VoiceInfo> {
    out.iter()
        .rev()
        .filter_map(|(_, id)| catalog.iter().find(|v| v.id == id))
        .find(|v| v.gender == gender)
}
