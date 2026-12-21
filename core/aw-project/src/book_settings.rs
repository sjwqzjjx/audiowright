// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按书保存的设置：放在 `book.settings_json` 里，一个键一份 JSON（如导出设置用 `export`）。
//! 读写都用 SQLite 的 JSON 函数只动这一个键，不同功能的键互不覆盖，也不需要改表结构。

use rusqlite::params;

use crate::{Project, ProjectError};

/// 键名只能是字母、数字、下划线（直接拼进 JSON 路径）。
fn json_path(key: &str) -> Result<String, ProjectError> {
    let ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok {
        return Err(ProjectError::Invalid(format!("设置键名不合法：{key}")));
    }
    Ok(format!("$.{key}"))
}

impl Project {
    /// 读一个按书保存的设置；没保存过时为 None。
    pub fn book_setting(&self, key: &str) -> Result<Option<serde_json::Value>, ProjectError> {
        let path = json_path(key)?;
        // `->` 总是返回 JSON 文本（字符串带引号），键不存在时为 NULL
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT settings_json -> ?1 FROM book WHERE id = ?2 AND json_valid(settings_json)",
                params![path, self.book_id],
                |r| r.get(0),
            )
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        raw.map(|t| {
            serde_json::from_str(&t)
                .map_err(|e| ProjectError::Corrupt(format!("书的设置无法解析：{e}")))
        })
        .transpose()
    }

    /// 写一个按书保存的设置（整份替换这个键的值）。
    /// settings_json 不是合法 JSON 时报 Corrupt，不覆写（否则别的功能存的键会全丢）。
    pub fn set_book_setting(
        &self,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<(), ProjectError> {
        let path = json_path(key)?;
        let text = serde_json::to_string(value)
            .map_err(|e| ProjectError::Invalid(format!("设置无法保存：{e}")))?;
        let changed = self.conn.execute(
            "UPDATE book SET settings_json = json_set(settings_json, ?1, json(?2)) \
             WHERE id = ?3 AND json_valid(settings_json)",
            params![path, text, self.book_id],
        )?;
        if changed == 0 {
            return Err(ProjectError::Corrupt(
                "书的设置已损坏，没有保存（请从备份恢复项目）".into(),
            ));
        }
        Ok(())
    }
}
