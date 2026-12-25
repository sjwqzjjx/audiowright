// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 切换前只读推演，接受时在同一写事务里重新计算并比对。取消只需丢弃计划。

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use rusqlite::{Transaction, params};

use crate::characters::{STALE_SET, refresh_line_counts};
use crate::history::Recorded;
use crate::render_manifest::same_profile;
use crate::{
    CLOUD_PROFILE_VOLC, CharacterInfo, Emotion, NarrationMode, Project, ProjectError, SegmentKind,
    SettingsStep, is_clone_profile,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceSwitch {
    Narrator(Option<String>),
    Character(i64, Option<String>),
    Segment(i64, Option<String>),
    /// 显式指定一句可改锁定句，批量操作跳过锁定句。
    Speaker(Vec<i64>, i64),
    Replace(String, String),
    Batch(Vec<(i64, Option<String>)>),
    /// 把角色 `from` 并进 `into`：全书台词（含锁定的）改归属，`from` 删掉，名字留作别名。
    Merge {
        from: i64,
        into: i64,
    },
    /// 只切换已生成的本机成品。渲染器的首选档位由调用方同步。
    Model(String),
    Profiles {
        model_profile: String,
        clone_model_profile: String,
    },
}

/// 接受切换的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchOutcome {
    /// 当前修订号，可用它撤销。没有改动时是原修订号。
    Applied(i64),
    /// 已切换，但这一步太大没能进历史，之前的历史也已清空。
    AppliedWithoutUndo,
    /// 太大、无法撤销，什么都没写。用户同意后用 `allow_permanent` 再试。
    TooLargeToUndo,
}

impl VoiceSwitch {
    fn is_profile(&self) -> bool {
        matches!(self, Self::Model(_) | Self::Profiles { .. })
    }

    /// 只按请求档位（含快照）比较，内存不足回退的实际模型不参与。
    fn changes_profile(&self, current: Option<&str>, voice: &str) -> bool {
        if current == Some(CLOUD_PROFILE_VOLC) || voice.starts_with("volc:") {
            return false;
        }
        let clone = current.is_some_and(is_clone_profile) || voice.starts_with("clone:");
        let target = match self {
            Self::Profiles {
                model_profile,
                clone_model_profile,
            } => {
                if clone {
                    clone_model_profile
                } else {
                    model_profile
                }
            }
            Self::Model(profile) if is_clone_profile(profile.trim()) == clone => profile,
            _ => return false,
        };
        current.is_none_or(|current| !same_profile(current, target.trim()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSwitchPlan {
    pub revision: i64,
    pub changed: bool,
    /// 朗读章中要重新合成的句子和所在章，按原书顺序。
    pub segment_ids: Vec<i64>,
    pub chapter_ids: Vec<i64>,
    /// 暂不朗读的章里会作废的成品句数，不在 `segment_ids` 里。不为 0 时也要请用户确认。
    pub muted_ready: u32,
    /// 逐句计费，不能把字符数相加后只取一次整。
    pub cloud_chars: Vec<u64>,
    change: VoiceSwitch,
    fallback: String,
    /// 影响范围和费用的内容摘要，涵盖不走编辑历史的换一版、全书替换和开关章节。
    /// 不含渲染结果，预览期间有句子合成完不算变化。
    snapshot: u64,
}

impl VoiceSwitchPlan {
    /// 换档位只重做本机成品、不产生费用，预览后刚完成的旧档位句一并重做，不要求句子逐一相同。
    fn still_valid(&self, current: &Self) -> bool {
        self.revision == current.revision
            && self.snapshot == current.snapshot
            && (self.change.is_profile()
                || (self.changed == current.changed
                    && self.segment_ids == current.segment_ids
                    && self.chapter_ids == current.chapter_ids
                    && self.cloud_chars == current.cloud_chars))
    }
}

type Voices = BTreeMap<i64, Option<String>>;

#[derive(Hash)]
struct Bindings {
    book: Option<String>,
    single: bool,
    roles: Voices,
    narrators: BTreeSet<i64>,
}

impl Bindings {
    fn load(project: &Project) -> Result<Self, ProjectError> {
        let book = project.default_voice_id()?;
        let single = project.narration_mode()? == NarrationMode::Single;
        let mut roles = Voices::new();
        let mut narrators = BTreeSet::new();
        let mut stmt = project
            .conn
            .prepare("SELECT id,voice_id,is_narrator FROM character WHERE book_id=?1")?;
        let mut rows = stmt.query([project.book_id])?;
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            roles.insert(id, r.get(1)?);
            if r.get::<_, bool>(2)? {
                narrators.insert(id);
            }
        }
        Ok(Self {
            book,
            single,
            roles,
            narrators,
        })
    }

    // 与渲染器一致：单句优先。单人忽略角色，多人旁白优先用书默认。
    fn resolve<'a>(
        &'a self,
        role: Option<i64>,
        line: Option<&'a str>,
        changes: Option<&'a Changes>,
        fallback: &'a str,
    ) -> &'a str {
        if let Some(voice) = clean(line) {
            return voice;
        }
        let book = changes.and_then(|c| c.book.as_ref()).unwrap_or(&self.book);
        let book = clean(book.as_deref());
        let character = role.and_then(|id| {
            let voice = changes
                .and_then(|c| c.roles.get(&id))
                .or_else(|| self.roles.get(&id))?;
            clean(voice.as_deref())
        });
        let voice = if self.single {
            book
        } else if role.is_none_or(|r| self.narrators.contains(&r)) {
            book.or(character)
        } else {
            character.or(book)
        };
        voice.unwrap_or(fallback.trim())
    }

    /// 与渲染器一致：只有多人模式下的非旁白角色带情绪。
    fn emotes(&self, role: Option<i64>, kind: SegmentKind) -> bool {
        !self.single
            && kind != SegmentKind::Heading
            && role.is_some_and(|r| !self.narrators.contains(&r))
    }
}

struct Prepared {
    changes: Changes,
    lines: BTreeSet<i64>,
    lexicon: Option<aw_text::Lexicon>,
}

/// 合并的两端，写入时要用到它们的名字和别名。
struct Merge {
    from: CharacterInfo,
    into: CharacterInfo,
}

impl Prepared {
    fn new(
        project: &Project,
        bindings: &Bindings,
        change: &VoiceSwitch,
    ) -> Result<Self, ProjectError> {
        let roles = &bindings.roles;
        let book = &bindings.book;
        let mut changes = Changes::default();
        let mut lines = BTreeSet::new();
        let mut lexicon = None;
        match change {
            VoiceSwitch::Character(id, voice) => changes.assign(roles, *id, voice.as_deref())?,
            VoiceSwitch::Batch(assignments) => {
                let mut seen = BTreeSet::new();
                for (id, voice) in assignments {
                    if !seen.insert(id) {
                        return Err(invalid("同一个角色不能重复分配声音"));
                    }
                    changes.assign(roles, *id, voice.as_deref())?;
                }
            }
            VoiceSwitch::Narrator(voice) => {
                let voice = clean(voice.as_deref());
                if book.as_deref() != voice {
                    changes.book = Some(voice.map(str::to_owned));
                }
            }
            VoiceSwitch::Replace(from, to) => {
                if from.trim().is_empty() || to.trim().is_empty() {
                    return Err(invalid("请指定要替换的声音和新声音"));
                }
                if from.trim() != to.trim() {
                    if clean(book.as_deref()) == Some(from.trim()) {
                        changes.book = Some(Some(to.trim().into()));
                    }
                    for (&id, old) in roles {
                        if clean(old.as_deref()) == Some(from.trim()) {
                            changes.assign(roles, id, Some(to))?;
                        }
                    }
                }
            }
            VoiceSwitch::Segment(id, _) => {
                lines.insert(*id);
            }
            VoiceSwitch::Speaker(ids, role) => {
                if !roles.contains_key(role) {
                    return Err(invalid("找不到这个角色"));
                }
                lines.extend(ids);
                if lines.is_empty() || lines.len() != ids.len() {
                    return Err(invalid("请选择不重复的句子"));
                }
                lexicon = Some(project.lexicon_for(Some(*role))?);
            }
            VoiceSwitch::Merge { from, into } => {
                if from == into {
                    return Err(invalid("请选择两个不同的角色"));
                }
                project.ensure_casting_idle()?;
                changes.merge = Some(Merge {
                    from: project.editable_character(*from)?,
                    into: project.editable_character(*into)?,
                });
                // 两边都没有单独设读法时朗读稿不会变，不必逐句重算
                let own = project.role_lexicons()?;
                if own.contains_key(from) || own.contains_key(into) {
                    lexicon = Some(project.lexicon_for(Some(*into))?);
                }
            }
            VoiceSwitch::Model(profile) => validate_profile(profile)?,
            VoiceSwitch::Profiles {
                model_profile,
                clone_model_profile,
            } => {
                validate_profile(model_profile)?;
                validate_profile(clone_model_profile)?;
            }
        }

        Ok(Self {
            changes,
            lines,
            lexicon,
        })
    }
}

#[derive(Default)]
struct Changes {
    book: Option<Option<String>>,
    roles: Voices,
    overrides: Voices,
    speakers: BTreeMap<i64, i64>,
    readings: BTreeMap<i64, String>,
    merge: Option<Merge>,
    stale: Vec<i64>,
}

fn validate_profile(profile: &str) -> Result<(), ProjectError> {
    if profile.trim().is_empty() || profile.trim() == CLOUD_PROFILE_VOLC {
        return Err(invalid("请选择本机模型档位"));
    }
    Ok(())
}

fn clean(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

impl Changes {
    fn assign(&mut self, roles: &Voices, id: i64, voice: Option<&str>) -> Result<(), ProjectError> {
        let old = roles.get(&id).ok_or_else(|| invalid("找不到这个角色"))?;
        let voice = clean(voice);
        if old.as_deref() != voice {
            self.roles.insert(id, voice.map(str::to_owned));
        }
        Ok(())
    }

    fn apply(&self, tx: &Transaction<'_>, book: i64) -> Result<(), ProjectError> {
        if let Some(voice) = &self.book {
            tx.execute(
                "UPDATE book SET default_voice_id=?1 WHERE id=?2",
                params![voice, book],
            )?;
        }
        for (id, voice) in &self.roles {
            tx.prepare_cached("UPDATE character SET voice_id=?1 WHERE id=?2")?
                .execute(params![voice, id])?;
        }
        for (id, voice) in &self.overrides {
            tx.prepare_cached("UPDATE segment SET voice_override=?1 WHERE id=?2")?
                .execute(params![voice, id])?;
        }
        for (id, role) in &self.speakers {
            tx.prepare_cached("UPDATE segment SET character_id=?1,speaker_locked=1,speaker_source='manual' WHERE id=?2")?
                .execute(params![role, id])?;
        }
        if !self.speakers.is_empty() {
            refresh_line_counts(tx, book)?;
        }
        if let Some(Merge { from, into }) = &self.merge {
            crate::character_identity::merge(tx, book, from, into)?;
        }
        for (id, text) in &self.readings {
            tx.prepare_cached("UPDATE segment SET text_spoken=?1 WHERE id=?2")?
                .execute(params![text, id])?;
        }
        let mut stale = tx.prepare(&format!("UPDATE segment SET {STALE_SET} WHERE id=?1"))?;
        for id in &self.stale {
            stale.execute([id])?;
        }
        Ok(())
    }
}

impl Project {
    /// 当前项目明确引用的声音，包括未朗读章节、未分台词的角色和被覆盖的默认声音。
    pub fn referenced_voice_ids(&self) -> Result<Vec<String>, ProjectError> {
        let mut stmt = self.conn.prepare(
            "SELECT default_voice_id FROM book WHERE id=?1
             UNION SELECT voice_id FROM character WHERE book_id=?1
             UNION SELECT s.voice_override FROM segment s JOIN chapter c ON c.id=s.chapter_id
               WHERE c.book_id=?1 AND s.voice_override IS NOT NULL",
        )?;
        let mut ids = BTreeSet::new();
        for value in stmt.query_map([self.book_id], |row| row.get::<_, Option<String>>(0))? {
            if let Some(voice) = clean(value?.as_deref()) {
                ids.insert(voice.to_owned());
            }
        }
        Ok(ids.into_iter().collect())
    }

    pub fn preview_voice_switch(
        &self,
        change: VoiceSwitch,
        fallback: &str,
    ) -> Result<VoiceSwitchPlan, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let (plan, _) = self.plan_switch(change, fallback)?;
        tx.commit()?;
        Ok(plan)
    }

    /// 接受后返回本步修订号，交给 replay_edit(revision, false) 撤销。
    pub fn accept_voice_switch(&self, plan: &VoiceSwitchPlan) -> Result<i64, ProjectError> {
        match self.accept_voice_switch_with(plan, None, false)? {
            SwitchOutcome::Applied(revision) => Ok(revision),
            _ => Err(invalid("切换范围太大，无法撤销")),
        }
    }

    /// `settings` 是切换前后的 App 偏好，随这一步进历史，撤销时由调用方还原。
    pub fn accept_voice_switch_with(
        &self,
        plan: &VoiceSwitchPlan,
        settings: Option<&SettingsStep>,
        allow_permanent: bool,
    ) -> Result<SwitchOutcome, ProjectError> {
        let tx = self.edit(match plan.change {
            VoiceSwitch::Model(_) | VoiceSwitch::Profiles { .. } => "切换模型档位",
            VoiceSwitch::Speaker(..) => "切换说话人",
            VoiceSwitch::Merge { .. } => "合并角色",
            _ => "切换声音",
        })?;
        let (current, changes) = self.plan_switch(plan.change.clone(), &plan.fallback)?;
        if !plan.still_valid(&current) {
            return Err(invalid("切换范围或项目已变化，请重新预览"));
        }
        if !current.changed {
            return Ok(SwitchOutcome::Applied(plan.revision));
        }
        changes.apply(&tx, self.book_id)?;
        crate::write::touch(&tx, self.book_id)?;
        Ok(match tx.finish(!allow_permanent, settings)? {
            Recorded::Undoable => SwitchOutcome::Applied(plan.revision + 1),
            Recorded::Cleared => SwitchOutcome::AppliedWithoutUndo,
            Recorded::TooLarge => SwitchOutcome::TooLargeToUndo,
        })
    }

    fn plan_switch(
        &self,
        change: VoiceSwitch,
        fallback: &str,
    ) -> Result<(VoiceSwitchPlan, Changes), ProjectError> {
        let bindings = Bindings::load(self)?;
        let Prepared {
            mut changes,
            mut lines,
            lexicon,
        } = Prepared::new(self, &bindings, &change)?;
        let mut guard = DefaultHasher::new();
        (self.path(), self.book_seed()?, &bindings).hash(&mut guard);
        let mut plan = VoiceSwitchPlan {
            revision: self.edit_revision()?,
            changed: changes.book.is_some() || !changes.roles.is_empty() || changes.merge.is_some(),
            segment_ids: vec![],
            chapter_ids: vec![],
            muted_ready: 0,
            cloud_chars: vec![],
            change,
            fallback: fallback.into(),
            snapshot: 0,
        };

        // 单句操作只按主键取目标；模型切换沿用档位比较规则，不按回退后的模型名比较。
        let (filter, arg) = match &plan.change {
            VoiceSwitch::Segment(..) | VoiceSwitch::Speaker(..) => (
                "s.id IN (SELECT value FROM json_each(?2))",
                serde_json::json!(lines).to_string(),
            ),
            VoiceSwitch::Batch(_) | VoiceSwitch::Character(..) => (
                "s.character_id IN (SELECT value FROM json_each(?2))",
                serde_json::json!(changes.roles.keys().collect::<Vec<_>>()).to_string(),
            ),
            VoiceSwitch::Merge { from, .. } => (
                "s.character_id IN (SELECT value FROM json_each(?2))",
                serde_json::json!([from]).to_string(),
            ),
            VoiceSwitch::Model(_) | VoiceSwitch::Profiles { .. } => (
                "s.status='Ready' AND s.render_key IS NOT NULL AND s.model_profile IS NOT ?2",
                CLOUD_PROFILE_VOLC.to_owned(),
            ),
            _ => ("s.kind<>'Pause'", String::new()),
        };
        let sql = format!(
            "SELECT s.id,s.chapter_id,c.narrate,s.kind,s.character_id,s.voice_override,
            s.text_spoken,s.nonce,s.text_uid,s.speaker_locked,s.spoken_override,
            coalesce(s.model_profile,s.model_id),s.emotion,s.intensity,
            s.status='Ready' AND s.render_key IS NOT NULL
            FROM segment s JOIN chapter c ON c.id=s.chapter_id
            WHERE c.book_id=?1 AND {filter} ORDER BY c.idx,s.idx"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let args: &[&dyn rusqlite::ToSql] = &[&self.book_id, &arg];
        let mut rows = stmt.query(&args[..stmt.parameter_count()])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let chapter = row.get(1)?;
            let narrate = row.get::<_, bool>(2)?;
            let kind = SegmentKind::parse(&row.get::<_, String>(3)?)?;
            let role = row.get::<_, Option<i64>>(4)?;
            let over = row.get::<_, Option<String>>(5)?;
            let text = row.get::<_, String>(6)?;
            let mut next_role = role;
            lines.remove(&id);
            match &plan.change {
                VoiceSwitch::Segment(_, voice) => {
                    if kind == SegmentKind::Pause {
                        return Err(invalid("停顿不能设置声音"));
                    }
                    let voice = clean(voice.as_deref());
                    if over.as_deref() != voice {
                        changes.overrides.insert(id, voice.map(str::to_owned));
                    }
                }
                VoiceSwitch::Replace(from, to)
                    if from.trim() != to.trim() && clean(over.as_deref()) == Some(from.trim()) =>
                {
                    changes.overrides.insert(id, Some(to.trim().into()));
                }
                VoiceSwitch::Speaker(ids, target) => {
                    if !matches!(kind, SegmentKind::Narration | SegmentKind::Dialogue) {
                        return Err(invalid("这一句不能指定说话人"));
                    }
                    let locked = row.get::<_, bool>(9)?;
                    if locked && ids.len() > 1 {
                        continue;
                    }
                    next_role = Some(*target);
                    if role != next_role || !locked {
                        changes.speakers.insert(id, *target);
                    }
                }
                VoiceSwitch::Merge { into, .. } => next_role = Some(*into),
                _ => {}
            }

            // 换了归属的句子按新角色的读法重算朗读稿；手改过朗读稿的不动
            if role != next_role
                && matches!(kind, SegmentKind::Narration | SegmentKind::Dialogue)
                && !row.get::<_, bool>(10)?
                && let Some(lex) = &lexicon
            {
                let s = self.segment(id)?;
                let spoken = crate::segments::spoken_for(kind, &s.text_raw, s.lang, lex);
                if spoken != text {
                    changes.readings.insert(id, spoken);
                }
            }

            let before = bindings.resolve(role, over.as_deref(), None, fallback);
            let next_override = changes.overrides.get(&id).unwrap_or(&over);
            let after = bindings.resolve(
                next_role,
                next_override.as_deref(),
                Some(&changes),
                fallback,
            );
            let spoken = changes.readings.get(&id).unwrap_or(&text);
            let profile = row.get::<_, Option<String>>(11)?;
            let emotion = row.get::<_, Option<String>>(12)?;
            // 声音没变，但台词从旁白改给角色（或反过来）时情绪指令跟着变。克隆声音不带情绪。
            let emotion_changed = bindings.emotes(role, kind) != bindings.emotes(next_role, kind)
                && !after.starts_with("clone:")
                && emotion
                    .as_deref()
                    .map(Emotion::parse)
                    .transpose()?
                    .is_some_and(|e| e != Emotion::Neutral);
            let invalidates_audio = kind != SegmentKind::Pause
                && (!text.trim().is_empty() || !spoken.trim().is_empty())
                && (before != after
                    || spoken != &text
                    || emotion_changed
                    || plan.change.changes_profile(profile.as_deref(), after));
            // 只改归属、声音仍相同的句子也要校验身份和内容，但不能让它重新计费。
            if !invalidates_audio
                && !changes.overrides.contains_key(&id)
                && !changes.speakers.contains_key(&id)
            {
                continue;
            }
            // 换档位时影响范围随渲染进度增减，不进摘要（见 `still_valid`）。
            if !plan.change.is_profile() {
                (
                    id,
                    chapter,
                    role,
                    &over,
                    row.get::<_, u32>(7)?,
                    row.get::<_, String>(8)?,
                    narrate,
                    before,
                    after,
                    spoken,
                    emotion,
                    row.get::<_, Option<f64>>(13)?.map(f64::to_bits),
                )
                    .hash(&mut guard);
            }
            if !invalidates_audio {
                continue;
            }
            if narrate && !spoken.trim().is_empty() {
                if plan.chapter_ids.last() != Some(&chapter) {
                    plan.chapter_ids.push(chapter);
                }
                plan.segment_ids.push(id);
                if after.starts_with("volc:") {
                    plan.cloud_chars.push(spoken.chars().count() as u64);
                }
            }
            if !narrate && row.get::<_, bool>(14)? {
                plan.muted_ready += 1;
            }
            // 暂不朗读的章也不能保留错误的就绪键，重新打开该章前不计费。
            changes.stale.push(id);
        }
        if !lines.is_empty() {
            return Err(invalid("找不到要切换的句子"));
        }
        plan.changed |= !changes.overrides.is_empty()
            || !changes.speakers.is_empty()
            || !changes.stale.is_empty();
        plan.snapshot = guard.finish();
        Ok((plan, changes))
    }
}
