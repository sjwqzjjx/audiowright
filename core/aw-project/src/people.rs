// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 全书角色档案的读写。只管存取，识别与归并规则在 aw-casting 的 dossier 模块。

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::casting_store::{aliases_from_json, aliases_to_json};
use crate::characters::{opt_age, opt_gender};
use crate::{AgeGroup, Gender, Project, ProjectError};

/// 条目是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonKind {
    Person,
    /// 称谓或一类人（“执法者”“少年”），只在当场有效。
    Group,
    /// 不是人。留着是为了下次不再问。
    Other,
}

impl PersonKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Group => "group",
            Self::Other => "other",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Person, Self::Group, Self::Other]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// 条目从哪来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonSource {
    /// 扫描全书后由 AI 整理。
    Ai,
    /// 工程里原有的角色。
    Project,
    /// 判某一章时发现，应用后写回。
    Chapter,
}

impl PersonSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::Project => "project",
            Self::Chapter => "chapter",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "project" => Self::Project,
            "chapter" => Self::Chapter,
            _ => Self::Ai,
        }
    }
}

/// 档案的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: Gender,
    pub age: AgeGroup,
    pub description: String,
    pub kind: PersonKind,
    pub source: PersonSource,
    pub mentions: u32,
    pub chapter_count: u32,
    pub first_chapter: Option<i64>,
    /// 首次出现的句子（正文改动后可能已不存在）。
    pub evidence_segment: Option<i64>,
    /// 对应的工程角色。
    pub character_id: Option<i64>,
    pub merged_into: Option<i64>,
    /// 用户改过。
    pub locked: bool,
    /// 用户标记“不是一个人”。
    pub excluded: bool,
    /// 名字、性别年龄有改动还没写进工程角色。
    pub pending: bool,
}

/// “可能是同一人”的建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonHint {
    pub from: i64,
    pub into: i64,
    pub reason: String,
    pub dismissed: bool,
}

/// 只在某一章里指某个人的称呼。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonLocal {
    pub person_id: i64,
    pub chapter_id: i64,
    pub surface: String,
}

/// 一次整理的结果。`people` 里编号为负的是新条目，建议与限定称呼用同一套编号引用。
#[derive(Debug, Clone, Default)]
pub struct DossierUpdate {
    pub fingerprint: String,
    pub people: Vec<Person>,
    pub hints: Vec<PersonHint>,
    pub locals: Vec<PersonLocal>,
}

const COLUMNS: &str = "id,name,aliases_json,gender,age,description,kind,source,mentions,
    chapter_count,first_chapter,evidence_segment,character_id,merged_into,locked,excluded,pending";

fn person_from_row(r: &Row<'_>) -> rusqlite::Result<Person> {
    Ok(Person {
        id: r.get(0)?,
        name: r.get(1)?,
        aliases: aliases_from_json(&r.get::<_, String>(2)?),
        gender: opt_gender(r.get(3)?),
        age: opt_age(r.get(4)?),
        description: r.get(5)?,
        kind: PersonKind::parse(&r.get::<_, String>(6)?).unwrap_or(PersonKind::Other),
        source: PersonSource::parse(&r.get::<_, String>(7)?),
        mentions: r.get(8)?,
        chapter_count: r.get(9)?,
        first_chapter: r.get(10)?,
        evidence_segment: r.get(11)?,
        character_id: r.get(12)?,
        merged_into: r.get(13)?,
        locked: r.get(14)?,
        excluded: r.get(15)?,
        pending: r.get(16)?,
    })
}

fn insert(tx: &Transaction<'_>, p: &Person) -> Result<i64, ProjectError> {
    tx.prepare_cached(
        "INSERT INTO casting_person(name,aliases_json,gender,age,description,kind,source,mentions,
         chapter_count,first_chapter,evidence_segment,character_id,locked,excluded,pending)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
    )?
    .execute(params![
        p.name,
        aliases_to_json(&p.aliases),
        p.gender.as_str(),
        p.age.as_str(),
        p.description,
        p.kind.as_str(),
        p.source.as_str(),
        p.mentions,
        p.chapter_count,
        p.first_chapter,
        p.evidence_segment,
        p.character_id,
        p.locked,
        p.excluded,
        p.pending
    ])?;
    Ok(tx.last_insert_rowid())
}

/// 改写能改的各列，返回改到的行数。
fn update(tx: &Transaction<'_>, p: &Person) -> Result<usize, ProjectError> {
    Ok(tx
        .prepare_cached(
            "UPDATE casting_person SET name=?1,aliases_json=?2,gender=?3,age=?4,
             description=?5,kind=?6,character_id=?7,merged_into=?8,locked=?9,excluded=?10,
             pending=?11 WHERE id=?12",
        )?
        .execute(params![
            p.name,
            aliases_to_json(&p.aliases),
            p.gender.as_str(),
            p.age.as_str(),
            p.description,
            p.kind.as_str(),
            p.character_id,
            p.merged_into,
            p.locked,
            p.excluded,
            p.pending,
            p.id
        ])?)
}

impl Project {
    /// 全部条目（含不是人的、已并走的），按提及次数从多到少。
    pub fn people(&self) -> Result<Vec<Person>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM casting_person ORDER BY mentions DESC, id"
        ))?;
        let rows = stmt.query_map([], person_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn person_hints(&self) -> Result<Vec<PersonHint>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT from_id,into_id,reason,dismissed FROM casting_person_hint ORDER BY from_id,into_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PersonHint {
                from: r.get(0)?,
                into: r.get(1)?,
                reason: r.get(2)?,
                dismissed: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn person_locals(&self) -> Result<Vec<PersonLocal>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT person_id,chapter_id,surface FROM casting_person_local ORDER BY chapter_id,surface",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PersonLocal {
                person_id: r.get(0)?,
                chapter_id: r.get(1)?,
                surface: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// （上次建档时的正文指纹，代号）。指纹为空表示还没建好。
    pub fn dossier_state(&self) -> Result<(String, i64), ProjectError> {
        Ok(self.conn.query_row(
            "SELECT fingerprint,generation FROM casting_dossier WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// 当前正文指纹的原料：章、是否朗读、正文版本。
    pub fn dossier_chapters(&self) -> Result<Vec<(i64, bool, i64)>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id,narrate,casting_epoch FROM chapter WHERE book_id=?1 ORDER BY idx",
        )?;
        let rows = stmt.query_map([self.book_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 存一次整理的结果（一个事务）。已有条目更新次数、出现位置，
    /// 用户没改过的补上空着的资料；用户在整理期间改过的条目不接受新的合并。
    pub fn save_dossier(&self, update: &DossierUpdate) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut ids: HashMap<i64, i64> = HashMap::new();
        for p in &update.people {
            let id = if p.id < 0 {
                insert(&tx, p)?
            } else {
                tx.prepare_cached(
                    "UPDATE casting_person SET mentions=?1,chapter_count=?2,first_chapter=?3,
                     evidence_segment=?4 WHERE id=?5",
                )?
                .execute(params![
                    p.mentions,
                    p.chapter_count,
                    p.first_chapter,
                    p.evidence_segment,
                    p.id
                ])?;
                // 工程原有的角色第一次经 AI 整理：补上空着的资料。用户改过的不动。
                tx.prepare_cached(
                    "UPDATE casting_person SET kind=?1,aliases_json=?2,gender=?3,age=?4,description=?5,
                       name=CASE WHEN character_id IS NULL THEN ?7 ELSE name END
                     WHERE id=?6 AND NOT locked AND NOT excluded",
                )?
                .execute(params![
                    p.kind.as_str(),
                    aliases_to_json(&p.aliases),
                    p.gender.as_str(),
                    p.age.as_str(),
                    p.description,
                    p.id,
                    p.name
                ])?;
                p.id
            };
            ids.insert(p.id, id);
        }
        let real = |id: i64| ids.get(&id).copied().unwrap_or(id);
        for p in &update.people {
            if let Some(into) = p.merged_into {
                tx.execute(
                    "UPDATE casting_person SET merged_into=?1 WHERE id=?2 AND merged_into IS NULL
                     AND NOT locked AND NOT excluded AND id<>?1
                     AND EXISTS (SELECT 1 FROM casting_person t WHERE t.id=?1 AND NOT t.excluded)",
                    params![real(into), real(p.id)],
                )?;
            }
        }
        for h in &update.hints {
            tx.execute(
                "INSERT OR IGNORE INTO casting_person_hint(from_id,into_id,reason,dismissed)
                 SELECT ?1,?2,?3,?4 WHERE ?1<>?2 AND NOT EXISTS
                 (SELECT 1 FROM casting_person_hint WHERE from_id=?2 AND into_id=?1)",
                params![real(h.from), real(h.into), h.reason, h.dismissed],
            )?;
        }
        for l in &update.locals {
            tx.execute(
                "INSERT OR IGNORE INTO casting_person_local(person_id,chapter_id,surface)
                 VALUES(?1,?2,?3)",
                params![real(l.person_id), l.chapter_id, l.surface],
            )?;
        }
        tx.execute(
            "UPDATE casting_dossier SET fingerprint=?1 WHERE id=1",
            [&update.fingerprint],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 按读到的旧值改写。旧值已被别处改过的跳过，不覆盖用户刚做的修改，下次核对时再补。
    pub fn replace_people(&self, changes: &[(&Person, Person)]) -> Result<(), ProjectError> {
        if changes.is_empty() {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        for (old, new) in changes {
            let now = tx
                .prepare_cached(&format!("SELECT {COLUMNS} FROM casting_person WHERE id=?1"))?
                .query_row([old.id], person_from_row)
                .optional()?;
            if now.as_ref() == Some(*old) {
                update(&tx, new)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 写回一组条目（用户修改）。编号为负的新建。
    pub fn write_people(&self, people: &[Person]) -> Result<(), ProjectError> {
        if people.is_empty() {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        for p in people {
            if p.id < 0 {
                insert(&tx, p)?;
            } else if update(&tx, p)? == 0 {
                return Err(ProjectError::Invalid("角色档案已变化，请重新核对".into()));
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 记下“不是同一人”，或新增一条建议。同一对只留一条，用户的否定不会被建议覆盖。
    pub fn set_person_hint(&self, hint: &PersonHint) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if hint.dismissed {
            tx.execute(
                "DELETE FROM casting_person_hint WHERE from_id=?2 AND into_id=?1",
                params![hint.from, hint.into],
            )?;
        }
        tx.execute(
            "INSERT INTO casting_person_hint(from_id,into_id,reason,dismissed)
             SELECT ?1,?2,?3,?4 WHERE NOT EXISTS
               (SELECT 1 FROM casting_person_hint WHERE from_id=?2 AND into_id=?1)
             ON CONFLICT(from_id,into_id) DO UPDATE SET dismissed=max(dismissed,excluded.dismissed)",
            params![hint.from, hint.into, hint.reason, hint.dismissed],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 重新整理：代号加一，只留用户改过的条目（和它们并进的条目）。下次选角时重新认识全书人物。
    pub fn reset_people(&self) -> Result<(), ProjectError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.casting_job()?.is_some() {
            return Err(ProjectError::Busy(
                "选角还没结束，请先应用或放弃，再重新整理角色档案".into(),
            ));
        }
        tx.execute_batch(
            "DELETE FROM casting_person WHERE NOT locked AND NOT excluded
               AND id NOT IN (SELECT merged_into FROM casting_person
                 WHERE locked AND merged_into IS NOT NULL)
               AND id NOT IN (SELECT from_id FROM casting_person_hint WHERE dismissed
                 UNION SELECT into_id FROM casting_person_hint WHERE dismissed);
             UPDATE casting_person SET mentions=0,aliases_json='[]',gender='unknown',age='unknown',
               description='',merged_into=NULL WHERE NOT locked AND NOT excluded;
             DELETE FROM casting_person_hint WHERE NOT dismissed;
             DELETE FROM casting_person_local;
             UPDATE casting_dossier SET fingerprint='',generation=generation+1 WHERE id=1;",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 台词已经判给这些条目或角色的章：本次任务的草稿，以及已应用、没锁定的台词。
    pub fn chapters_of_people(
        &self,
        people: &[i64],
        characters: &[i64],
    ) -> Result<Vec<i64>, ProjectError> {
        let json = |ids: &[i64]| serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        let mut stmt = self.conn.prepare(
            "SELECT id FROM chapter WHERE id IN (
               SELECT s.chapter_id FROM segment s JOIN casting_draft d ON d.segment_id=s.id
                 WHERE d.person_id IN (SELECT value FROM json_each(?1))
               UNION SELECT chapter_id FROM segment WHERE NOT speaker_locked AND kind='Dialogue'
                 AND character_id IN (SELECT value FROM json_each(?2))
             ) ORDER BY idx",
        )?;
        let rows = stmt.query_map([json(people), json(characters)], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 别的连接（界面）提交过修改时会变，任务线程据此决定要不要重读档案。
    pub fn data_version(&self) -> Result<i64, ProjectError> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    /// 只读一章的正文，扫描全书人名时用：（句子编号，段落，是否台词，文字）。不含标题。
    pub fn chapter_body(
        &self,
        chapter: i64,
    ) -> Result<Vec<(i64, u32, bool, String)>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id,para_idx,kind='Dialogue',text_raw FROM segment
             WHERE chapter_id=?1 AND kind IN ('Dialogue','Narration') ORDER BY idx",
        )?;
        let rows = stmt.query_map([chapter], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
