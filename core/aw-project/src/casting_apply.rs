// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 审核应用（设计 §3.4，一个事务）：建角色 / 合并别名 → 写每句说话人、情绪、强度、置信度
//! （跳过 speaker_locked 和已删除的句子）→ 内容变了的句子置过时 → 重算台词数 → 清空草稿和任务
//! → 给还没有声音的角色自动分配声音。

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::casting_store::{
    EXPIRED, PLAN_VERSION, aliases_from_json, aliases_to_json, clear_casting,
};
use crate::characters::{STALE_SET, count, opt_age, opt_gender, refresh_line_counts};
use crate::{AgeGroup, Emotion, Gender, Project, ProjectError, intensity_tier};

/// 应用时要建或更新的角色。`key` 是 `PlanLine::character_key` 引用它的名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCharacter {
    pub key: String,
    pub existing_id: Option<i64>,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
}

/// 一句的结果。`character_key` 为空时只清零置信度，保留说话人和情绪。
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLine {
    pub segment_id: i64,
    pub character_key: Option<String>,
    pub emotion: Emotion,
    pub intensity: f32,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ApplyPlan {
    pub characters: Vec<PlanCharacter>,
    pub lines: Vec<PlanLine>,
}

/// 自动分配声音的输入：本书的非旁白角色（含已有声音的，分配时要避开它们的声音）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceCandidate {
    pub id: i64,
    pub name: String,
    pub gender: Gender,
    pub age: AgeGroup,
    pub line_count: u32,
    pub voice_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApplyStats {
    pub created: u32,
    pub updated_segments: u32,
    pub voices_assigned: u32,
}

/// 分配声音的回调：返回 (角色 id, 声音 id)，只应包含 voice_id 为空的角色。
pub type AssignVoices<'a> = dyn Fn(&[VoiceCandidate]) -> Vec<(i64, String)> + 'a;

type AssignWithRelations<'a> =
    dyn Fn(&[VoiceCandidate], &[VoiceRelation]) -> Vec<(i64, String)> + 'a;

impl Project {
    pub fn apply_casting(
        &self,
        plan: &ApplyPlan,
        assign: &AssignVoices<'_>,
    ) -> Result<ApplyStats, ProjectError> {
        self.apply_plan(plan, &|chars, _| assign(chars), &HashMap::new(), None, None)
    }

    /// 审核层已把人工指定的角色写入计划；这里在同一事务内校验草稿、保存并锁定。
    pub fn apply_casting_with_corrections(
        &self,
        plan: &ApplyPlan,
        assign: &AssignWithRelations<'_>,
        corrected: &HashSet<i64>,
    ) -> Result<ApplyStats, ProjectError> {
        self.apply_plan(plan, assign, &HashMap::new(), Some(corrected), None)
    }

    /// `preferred`：`PlanCharacter::key` → 审核时已经听过的声音，先于 `assign` 写入。
    pub fn apply_checked_review(
        &self,
        plan: &ApplyPlan,
        assign: &AssignWithRelations<'_>,
        preferred: &HashMap<String, String>,
        corrected: &HashSet<i64>,
        version: i64,
    ) -> Result<ApplyStats, ProjectError> {
        self.apply_plan(plan, assign, preferred, Some(corrected), Some(version))
    }

    fn apply_plan(
        &self,
        plan: &ApplyPlan,
        assign: &AssignWithRelations<'_>,
        preferred: &HashMap<String, String>,
        review: Option<&HashSet<i64>>,
        expected: Option<i64>,
    ) -> Result<ApplyStats, ProjectError> {
        let tx = self.edit("应用选角")?;
        if let Some(expected) = expected
            && self.review_version()? != expected
        {
            return Err(ProjectError::Invalid(
                "选角草稿或工程已变化，请重新核对".into(),
            ));
        }
        // 计划在事务外生成，必须取得写锁后再检查，防止审核期间原文或锁定状态变化。
        let version = tx
            .query_row(
                "SELECT plan_version, state FROM casting_job WHERE book_id = ?1",
                [self.book_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let drafted = version.is_some();
        // 编辑可能刚好发生在计划构建与提交之间。在写锁内检查，避免清掉补跑标记。
        if drafted
            && tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM casting_redo_chapter)",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(ProjectError::Invalid(
                "正文或朗读范围已变更，请先重新选角受影响的章节，再应用审核结果".into(),
            ));
        }
        match version {
            None if review.is_none() => {}
            Some((PLAN_VERSION, state)) if review.is_none() || state == "PendingReview" => {}
            _ => return Err(ProjectError::Invalid(EXPIRED.into())),
        }
        // 应用选角任务时只写仍有草稿的句子：审核期间改过的句子草稿已随句删除，
        // 新句可能复用了旧 ID，计划里的旧答案不能写上去。
        let used = writable_roles(&tx, plan, drafted)?;
        let mut stats = ApplyStats::default();
        let mut ids: HashMap<&str, i64> = HashMap::new();
        for c in &plan.characters {
            let id = match c.existing_id {
                Some(id) => {
                    merge_into_existing(&tx, self.book_id, id, c)?;
                    id
                }
                None if !used.contains(c.key.as_str()) => continue,
                None => {
                    stats.created += 1;
                    insert_character(&tx, self.book_id, c)?
                }
            };
            ids.insert(c.key.as_str(), id);
        }
        let mut locked = 0;
        for l in &plan.lines {
            let target = l.character_key.as_deref().and_then(|k| ids.get(k).copied());
            let manual = review.is_some_and(|set| set.contains(&l.segment_id));
            if write_line(&tx, l, target, manual, drafted)? {
                stats.updated_segments += 1;
            }
            locked += usize::from(manual);
        }
        if review.is_some_and(|set| set.len() != locked) {
            return Err(ProjectError::Invalid(
                "纠正的台词不在本次审核中，请重新核对".into(),
            ));
        }
        refresh_line_counts(&tx, self.book_id)?;
        // 应用选角结果即多人演播。原来是单人时，已就绪的台词是按书的默认声音合成的：
        // 全部置过时（含说话人没变的句子和锁定句），没变的会直接命中缓存
        let was_single: bool = tx.query_row(
            "SELECT narration_mode = 'single' FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        if was_single {
            tx.execute(
                "UPDATE book SET narration_mode = 'multi' WHERE id = ?1",
                [self.book_id],
            )?;
            tx.execute(
                &format!(
                    "UPDATE segment SET {STALE_SET} WHERE status = 'Ready' AND kind = 'Dialogue' \
                     AND chapter_id IN (SELECT id FROM chapter WHERE book_id = ?1)"
                ),
                [self.book_id],
            )?;
        }
        self.refresh_readings(
            &tx,
            &plan
                .lines
                .iter()
                .map(|line| line.segment_id)
                .collect::<Vec<_>>(),
        )?;
        clear_casting(&tx, self.book_id)?;
        let chosen: HashMap<i64, &String> = preferred
            .iter()
            .filter_map(|(key, voice)| Some((*ids.get(key.as_str())?, voice)))
            .collect();
        stats.voices_assigned = assign_voices(
            &tx,
            self.book_id,
            &|roles, relations| assign_after_chosen(roles, relations, &chosen, assign),
            review.is_some(),
        )?;
        tx.commit()?;
        Ok(stats)
    }
}

/// 每个新角色至少要有一句当前仍能写入的台词，避免审核后手动锁定留下空角色。
fn writable_roles<'a>(
    tx: &Transaction<'_>,
    plan: &'a ApplyPlan,
    drafted: bool,
) -> Result<HashSet<&'a str>, ProjectError> {
    let mut stmt = tx.prepare_cached(if drafted {
        "SELECT 1 FROM segment s JOIN casting_draft d ON d.segment_id = s.id \
         WHERE s.id = ?1 AND s.kind = 'Dialogue' AND s.speaker_locked = 0"
    } else {
        "SELECT 1 FROM segment WHERE id = ?1 AND kind = 'Dialogue' AND speaker_locked = 0"
    })?;
    let mut used = HashSet::new();
    for line in &plan.lines {
        if let Some(key) = line.character_key.as_deref()
            && !used.contains(key)
            && stmt.exists([line.segment_id])?
        {
            used.insert(key);
        }
    }
    Ok(used)
}

fn insert_character(
    tx: &Transaction<'_>,
    book_id: i64,
    c: &PlanCharacter,
) -> Result<i64, ProjectError> {
    tx.execute(
        "INSERT INTO character (book_id, name, aliases_json, gender, age, description) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            book_id,
            c.name,
            aliases_to_json(&c.aliases),
            c.gender.as_str(),
            c.age.as_str(),
            c.description
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// (name, aliases_json, gender, age, description)
type ExistingRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);
/// (character_id, emotion, intensity, speaker_locked)
type SegmentRow = (Option<i64>, Option<String>, Option<f64>, bool);

/// 已有角色：并入新别名；性别、年龄、描述是空或未知时用 AI 推断的补上（不覆盖用户设的）。
fn merge_into_existing(
    tx: &Transaction<'_>,
    book_id: i64,
    id: i64,
    c: &PlanCharacter,
) -> Result<(), ProjectError> {
    let row: Option<ExistingRow> = tx
        .query_row(
            "SELECT name, aliases_json, gender, age, description FROM character WHERE id = ?1 AND book_id = ?2",
            params![id, book_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((name, aliases, gender, age, description)) = row else {
        return Err(ProjectError::Invalid(format!("角色“{}”已经不存在", c.name)));
    };
    let mut merged = aliases_from_json(&aliases);
    for a in std::iter::once(&c.name).chain(&c.aliases) {
        if *a != name && !merged.contains(a) {
            merged.push(a.clone());
        }
    }
    let gender = match opt_gender(gender) {
        Gender::Unknown => c.gender,
        g => g,
    };
    let age = match opt_age(age) {
        AgeGroup::Unknown => c.age,
        a => a,
    };
    let description = description
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| c.description.clone());
    tx.execute(
        "UPDATE character SET aliases_json = ?1, gender = ?2, age = ?3, description = ?4 WHERE id = ?5",
        params![aliases_to_json(&merged), gender.as_str(), age.as_str(), description, id],
    )?;
    Ok(())
}

/// 写一句；返回内容（说话人、情绪、强度档位）是否变了。锁定或已删除的句子跳过；
/// `drafted` 时没有草稿的句子（审核期间改过正文）也跳过。
fn write_line(
    tx: &Transaction<'_>,
    l: &PlanLine,
    target: Option<i64>,
    manual: bool,
    drafted: bool,
) -> Result<bool, ProjectError> {
    // 全书几万句逐句写：语句都要缓存，带撤销触发器的 UPDATE 编译一次比执行一次还贵
    let row: Option<SegmentRow> = tx
        .prepare_cached(
            "SELECT character_id, emotion, intensity, speaker_locked FROM segment WHERE id = ?1 AND kind = 'Dialogue'",
        )?
        .query_row([l.segment_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    let Some((old_char, old_e, old_i, false)) = row else {
        if manual {
            return Err(ProjectError::Invalid(
                "纠正的台词已锁定或不存在，请重新核对".into(),
            ));
        }
        return Ok(false);
    };
    let has_draft = (manual || drafted)
        && tx
            .prepare_cached("SELECT 1 FROM casting_draft WHERE segment_id = ?1")?
            .exists([l.segment_id])?;
    if manual && (target.is_none() || !has_draft) {
        return Err(ProjectError::Invalid(
            "纠正的角色或台词草稿不存在，请重新核对".into(),
        ));
    }
    if drafted && !has_draft {
        return Ok(false);
    }
    let Some(new_char) = target else {
        tx.prepare_cached("UPDATE segment SET confidence = 0 WHERE id = ?1")?
            .execute([l.segment_id])?;
        return Ok(false);
    };
    let (locked, mode): (bool, String) = tx
        .prepare_cached("SELECT emotion_locked,performance FROM segment WHERE id=?1")?
        .query_row([l.segment_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let intensity = crate::refine::effective(&mode, l.intensity);
    let changed = Some(new_char) != old_char
        || !locked
            && (old_e.as_deref() != Some(l.emotion.as_str())
                || old_i.is_none_or(|v| intensity_tier(v as f32) != intensity_tier(intensity)));
    let stale = if changed {
        format!(", {STALE_SET}")
    } else {
        String::new()
    };
    tx.prepare_cached(
        &format!(
            "UPDATE segment SET character_id = ?1, emotion = CASE WHEN emotion_locked THEN emotion ELSE ?2 END,
             intensity = CASE WHEN emotion_locked THEN intensity ELSE ?3 END, confidence = ?4,
             base_intensity=CASE WHEN emotion_locked THEN base_intensity ELSE ?7 END,
             emotion_source=CASE WHEN emotion_locked THEN emotion_source ELSE 'casting' END,
             speaker_source=CASE WHEN ?5 THEN 'manual' ELSE 'casting' END, \
             speaker_locked = ?5{stale} WHERE id = ?6"
        ),
    )?
    .execute(
        params![
            new_char,
            l.emotion.as_str(),
            f64::from(intensity),
            if manual { 1.0 } else { f64::from(l.confidence) },
            manual,
            l.segment_id,l.intensity
        ],
    )?;
    Ok(changed)
}

/// （角色甲、角色乙、相邻换人次数、同场共现次数）。角色 id 小的排在前面。
type VoiceRelation = (i64, i64, u32, u32);

/// 在写入说话人后读取实际台词，包含手动锁定的句子。遇到换场旁白清空窗口，场内用最近
/// 8 轮、最多 24 句估计同场；两轮之间允许夹两句旁白。每轮对同一角色只计一次。
fn voice_relations(
    tx: &Transaction<'_>,
    book_id: i64,
    candidates: &[VoiceCandidate],
) -> Result<Vec<VoiceRelation>, ProjectError> {
    let roles: HashSet<_> = candidates.iter().map(|c| c.id).collect();
    let mut counts = HashMap::<(i64, i64), (u32, u32)>::new();
    let mut recent = std::collections::VecDeque::<(i64, i64)>::new();
    let mut chapter = None;
    let mut seen = Vec::with_capacity(8);
    let mut narration = String::new();
    let mut paragraph = None;
    let mut stmt = tx.prepare(
        "SELECT s.chapter_id, s.idx, CASE WHEN s.kind = 'Dialogue' AND s.voice_override IS NULL \
         THEN s.character_id END, CASE WHEN s.kind = 'Narration' THEN s.text_raw END, \
         s.para_idx, s.lang = 'en', EXISTS(SELECT 1 FROM scene b WHERE b.start_uid=s.text_uid) \
         FROM chapter ch JOIN segment s ON s.chapter_id = ch.id \
         WHERE ch.book_id = ?1 AND s.kind IN ('Dialogue', 'Heading', 'Narration') \
         ORDER BY ch.idx, ch.id, s.idx",
    )?;
    let mut rows = stmt.query([book_id])?;
    while let Some(row) = rows.next()? {
        let ch = row.get::<_, i64>(0)?;
        let idx = row.get::<_, i64>(1)?;
        if chapter != Some(ch) || row.get::<_, bool>(6)? {
            recent.clear();
            narration.clear();
            paragraph = None;
            chapter = Some(ch);
        }
        // 与选角的 lines_from_segments 一致，同段连续旁白合成一行再判断换场。
        let para = row.get::<_, i64>(4)?;
        let text = row.get::<_, Option<String>>(3)?;
        if paragraph.is_some() && (paragraph != Some(para) || text.is_none()) {
            if aw_text::is_scene_break(&narration) {
                recent.clear();
            }
            narration.clear();
            paragraph = None;
        }
        if let Some(text) = text {
            if !recent.is_empty() {
                if paragraph.is_some() && row.get::<_, bool>(5)? {
                    narration.push(' ');
                }
                narration.push_str(text.trim());
                paragraph = Some(para);
            }
            continue;
        }
        // 标题、未知说话人或单句另指定音色时，不把两侧的人物当作直接对话。
        let Some(id) = row
            .get::<_, Option<i64>>(2)?
            .filter(|id| roles.contains(id))
        else {
            recent.clear();
            continue;
        };
        while recent.front().is_some_and(|&(at, _)| idx - at > 24) {
            recent.pop_front();
        }
        if let Some((at, last)) = recent.back_mut()
            && *last == id
        {
            *at = idx;
            continue;
        }
        seen.clear();
        for (i, &(at, other)) in recent.iter().rev().enumerate() {
            if other == id || seen.contains(&other) {
                continue;
            }
            seen.push(other);
            let pair = (id.min(other), id.max(other));
            let (turns, scenes) = counts.entry(pair).or_default();
            if i == 0 && idx - at <= 3 {
                *turns += 1;
            }
            *scenes += 1;
        }
        if recent.len() == 8 {
            recent.pop_front();
        }
        recent.push_back((idx, id));
    }
    let mut result: Vec<_> = counts
        .into_iter()
        .map(|((a, b), (t, s))| (a, b, t, s))
        .collect();
    result.sort_unstable();
    Ok(result)
}

/// 先写入已经选定的声音，再让 `assign` 在避开它们的前提下分配其余角色。
fn assign_after_chosen(
    roles: &[VoiceCandidate],
    relations: &[VoiceRelation],
    chosen: &HashMap<i64, &String>,
    assign: &AssignWithRelations<'_>,
) -> Vec<(i64, String)> {
    let fixed: Vec<(i64, String)> = roles
        .iter()
        .filter(|r| r.voice_id.is_none())
        .filter_map(|r| Some((r.id, (*chosen.get(&r.id)?).clone())))
        .collect();
    let filled: Vec<VoiceCandidate> = roles
        .iter()
        .map(|r| VoiceCandidate {
            voice_id: r
                .voice_id
                .clone()
                .or_else(|| chosen.get(&r.id).map(|v| (*v).clone())),
            ..r.clone()
        })
        .collect();
    let rest = assign(&filled, relations);
    fixed.into_iter().chain(rest).collect()
}

fn assign_voices(
    tx: &Transaction<'_>,
    book_id: i64,
    assign: &AssignWithRelations<'_>,
    with_relations: bool,
) -> Result<u32, ProjectError> {
    let candidates: Vec<VoiceCandidate> = {
        let mut stmt = tx.prepare(
            "SELECT id, name, gender, age, line_count, voice_id FROM character \
             WHERE book_id = ?1 AND is_narrator = 0 ORDER BY line_count DESC, id",
        )?;
        stmt.query_map([book_id], |r| {
            Ok(VoiceCandidate {
                id: r.get(0)?,
                name: r.get(1)?,
                gender: opt_gender(r.get(2)?),
                age: opt_age(r.get(3)?),
                line_count: r.get(4)?,
                voice_id: r.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    let mut available: HashSet<_> = candidates
        .iter()
        .filter(|c| c.voice_id.is_none())
        .map(|c| c.id)
        .collect();
    let relations = if with_relations && !available.is_empty() && candidates.len() > 1 {
        voice_relations(tx, book_id, &candidates)?
    } else {
        Vec::new()
    };
    let mut changed = Vec::new();
    let mut set_voice = tx.prepare("UPDATE character SET voice_id = ?1 WHERE id = ?2")?;
    for (id, voice) in assign(&candidates, &relations) {
        if !available.remove(&id) {
            continue;
        }
        set_voice.execute(params![voice, id])?;
        changed.push(id);
    }
    // 按角色批量置过时，避免每分一个声音都重新扫描全书。分块限制 SQL 参数数。
    for ids in changed.chunks(500) {
        let slots = vec!["?"; ids.len()].join(",");
        tx.execute(
            &format!(
                "UPDATE segment SET {STALE_SET} WHERE character_id IN ({slots}) \
                 AND kind NOT IN ('Pause', 'Heading')"
            ),
            rusqlite::params_from_iter(ids),
        )?;
    }
    Ok(count(changed.len()))
}
