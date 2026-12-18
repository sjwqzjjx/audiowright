// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 每本书一份发音词典。改动后对原文含相关词的句子（非人工覆盖）重算朗读文本。

use rusqlite::params;

use crate::{Project, ProjectError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconEntry {
    pub id: i64,
    pub term: String,
    pub reading: String,
}

fn validate(term: &str) -> Result<String, ProjectError> {
    let t = term.trim();
    if t.is_empty() {
        return Err(ProjectError::Invalid("词典的原词不能为空".into()));
    }
    Ok(t.to_string())
}

fn map_unique(e: rusqlite::Error) -> ProjectError {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ConstraintViolation) => {
            ProjectError::Invalid("词典里已经有这个词".into())
        }
        _ => e.into(),
    }
}

impl Project {
    pub fn lexicon_list(&self) -> Result<Vec<LexiconEntry>, ProjectError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, term, reading FROM lexicon WHERE book_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map([self.book_id], |r| {
            Ok(LexiconEntry {
                id: r.get(0)?,
                term: r.get(1)?,
                reading: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// 加一条。返回朗读文本因此改变的句数。
    pub fn lexicon_add(&self, term: &str, reading: &str) -> Result<u32, ProjectError> {
        let term = validate(term)?;
        self.conn
            .execute(
                "INSERT INTO lexicon (book_id, term, reading) VALUES (?1, ?2, ?3)",
                params![self.book_id, term, reading],
            )
            .map_err(map_unique)?;
        self.recompute_spoken(Some(&[term.as_str()]))
    }

    /// 改一条（原词也可以改）。返回朗读文本因此改变的句数。
    pub fn lexicon_update(
        &self,
        id: i64,
        term: &str,
        reading: &str,
    ) -> Result<u32, ProjectError> {
        let term = validate(term)?;
        let old = self.entry(id)?;
        self.conn
            .execute(
                "UPDATE lexicon SET term = ?1, reading = ?2 WHERE id = ?3",
                params![term, reading, id],
            )
            .map_err(map_unique)?;
        self.recompute_spoken(Some(&[old.term.as_str(), term.as_str()]))
    }

    /// 删一条。返回朗读文本因此改变的句数。
    pub fn lexicon_remove(&self, id: i64) -> Result<u32, ProjectError> {
        let old = self.entry(id)?;
        self.conn
            .execute("DELETE FROM lexicon WHERE id = ?1", [id])?;
        self.recompute_spoken(Some(&[old.term.as_str()]))
    }

    fn entry(&self, id: i64) -> Result<LexiconEntry, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT id, term, reading FROM lexicon WHERE id = ?1 AND book_id = ?2",
            params![id, self.book_id],
            |r| {
                Ok(LexiconEntry {
                    id: r.get(0)?,
                    term: r.get(1)?,
                    reading: r.get(2)?,
                })
            },
        )?)
    }
}
