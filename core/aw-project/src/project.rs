// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 打开项目：检查路径和表结构版本，必要时按规范化版本重算朗读文本。

use std::path::{Path, PathBuf};

use aw_text::{Lang, Lexicon, NORMALIZER_VERSION};
use rusqlite::{Connection, OpenFlags, params};

use crate::schema::{DB_FILE, SCHEMA_VERSION, configure, migrate, open_database, seed_from_sql};
use crate::segments::spoken_for;
use crate::{ProjectError, SegmentKind, SegmentStatus};

/// 一个打开的 `.awproj` 项目。可以同时打开多个（WAL，写时互相等锁）；渲染器另有项目级锁。
pub struct Project {
    pub(crate) path: PathBuf,
    pub(crate) conn: Connection,
    pub(crate) book_id: i64,
}

impl Project {
    /// 打开项目。外置盘没挂载 / 路径不存在 → NotFound；无权限 → PermissionDenied；
    /// 表结构比当前程序新 → SchemaTooNew；不是项目 → Corrupt。
    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ProjectError::NotFound,
            _ => e.into(),
        })?;
        if !meta.is_dir() {
            return Err(ProjectError::Corrupt(
                "项目应该是一个文件夹（.awproj）".into(),
            ));
        }
        let db = path.join(DB_FILE);
        match std::fs::metadata(&db) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ProjectError::Corrupt(format!("缺少 {DB_FILE}")));
            }
            Err(e) => return Err(e.into()),
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = open_database(&db, flags)?;
        configure(&conn)?;
        check_version(&conn)?;
        migrate(&conn)?;
        let (book_id, complete): (i64, bool) = conn
            .query_row(
                "SELECT id, import_complete FROM book ORDER BY id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| ProjectError::Corrupt(format!("读不到书的信息：{e}")))?;
        if !complete {
            return Err(ProjectError::Corrupt(
                "项目没有建完（建项目时被中断），请删除后重新导入".into(),
            ));
        }
        let project = Self {
            path: path.to_path_buf(),
            conn,
            book_id,
        };
        project.renormalize_if_outdated()?;
        Ok(project)
    }

    /// 只读打开一个已经由 `open` 打开过（迁移、建完）的项目：导出等长时间的读取用它，
    /// 不占界面共用的连接。不迁移、不重算朗读文本；表结构版本不是当前版本时报错。
    pub fn open_read_only(path: &Path) -> Result<Self, ProjectError> {
        let db = path.join(DB_FILE);
        if let Err(e) = std::fs::metadata(&db) {
            return Err(match e.kind() {
                std::io::ErrorKind::NotFound => ProjectError::NotFound,
                _ => e.into(),
            });
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&db, flags)?;
        conn.busy_timeout(crate::schema::BUSY_TIMEOUT)?;
        let version: u32 =
            conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(ProjectError::Invalid(
                "项目需要先在声剧坊里打开一次再导出".into(),
            ));
        }
        let book_id: i64 =
            conn.query_row("SELECT id FROM book ORDER BY id LIMIT 1", [], |r| r.get(0))?;
        Ok(Self {
            path: path.to_path_buf(),
            conn,
            book_id,
        })
    }

    /// 这一章是否属于本书（一次主键查询，不扫句子）。
    pub fn has_chapter(&self, chapter_id: i64) -> Result<bool, ProjectError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT 1 FROM chapter WHERE id = ?1 AND book_id = ?2")?;
        Ok(stmt.exists(params![chapter_id, self.book_id])?)
    }

    /// 上次崩溃或退出时正在合成的句子回到待合成。只能由拿到渲染锁的渲染器调用：
    /// 打开项目时不做，否则界面另开一个连接会把正在运行的渲染器的句子复位。
    pub fn reset_rendering(&self) -> Result<u32, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET status = ?1 WHERE status = ?2",
            params![
                SegmentStatus::Pending.as_str(),
                SegmentStatus::Rendering.as_str()
            ],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 数据库文件已经不在了还报“损坏”，其实是磁盘断开：按存放位置不可用处理，接回后可以继续。
    pub fn explain(&self, e: &ProjectError) -> ProjectError {
        match e {
            ProjectError::Corrupt(_) if !self.path.join(DB_FILE).exists() => {
                ProjectError::StorageUnavailable
            }
            e => e.clone(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 建书时随机生成的种子，参与每句的 seed 计算。
    pub fn book_seed(&self) -> Result<u64, ProjectError> {
        let v: Option<i64> = self.conn.query_row(
            "SELECT book_seed FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        v.map(seed_from_sql)
            .ok_or_else(|| ProjectError::Corrupt("书缺少随机种子".into()))
    }

    pub(crate) fn load_lexicon(&self) -> Result<Lexicon, ProjectError> {
        let mut stmt = self
            .conn
            .prepare("SELECT term, reading FROM lexicon WHERE book_id = ?1 ORDER BY id")?;
        let entries = stmt
            .query_map([self.book_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<(String, String)>, _>>()?;
        Ok(Lexicon::new(entries))
    }

    /// 规范化规则升级后，按当前版本重算所有非人工覆盖的句子。返回朗读文本变了的句数。
    /// 这是打开工程时的自动维护，不进撤销历史（否则会清掉重做分支，撤销后句子的规范化版本
    /// 退回旧值而书级版本已是最新，以后再也不会重算）。旧历史是按旧规则记的，撤销会把原文
    /// 和新算的朗读文本拼错，所以一并清空并留一条说明。
    fn renormalize_if_outdated(&self) -> Result<u32, ProjectError> {
        let version: u32 = self.conn.query_row(
            "SELECT normalizer_version FROM book WHERE id = ?1",
            [self.book_id],
            |r| r.get(0),
        )?;
        if version >= NORMALIZER_VERSION {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let changed = self.recompute_in(&tx, None)?;
        tx.execute(
            "UPDATE book SET normalizer_version = ?1 WHERE id = ?2",
            params![NORMALIZER_VERSION, self.book_id],
        )?;
        if tx.execute("DELETE FROM edit_log", [])? > 0 {
            tx.execute(
                "UPDATE edit_state SET revision = revision + 1, \
                 notice = '朗读文本规则已升级并重算，之前的撤销记录已清空'",
                [],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn recompute_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        only_containing: Option<&[&str]>,
    ) -> Result<u32, ProjectError> {
        let lexicon = self.load_lexicon()?;
        let roles = self.role_lexicons()?;
        // 大书修改单个词条时，在 SQLite 中先排除无关的行，不复制整本正文。
        let needle = only_containing.and_then(|terms| match terms {
            [s] => Some(*s),
            _ => None,
        });
        let rows = {
            let mut stmt = tx.prepare(
                "SELECT s.id, s.kind, s.text_raw, s.text_spoken, s.lang, s.character_id FROM segment s \
                 JOIN chapter c ON c.id = s.chapter_id \
                 WHERE c.book_id = ?1 AND s.spoken_override = 0 AND s.kind != 'Pause' \
                 AND (?2 IS NULL OR instr(s.text_raw,?2)>0)",
            )?;
            stmt.query_map(params![self.book_id, needle], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let mut changed = 0u32;
        {
            let mut update = tx.prepare_cached(
                "UPDATE segment SET text_spoken = ?1, status = ?2, normalizer_version = ?3, rev = rev + 1 \
                 WHERE id = ?4",
            )?;
            let mut bump =
                tx.prepare_cached("UPDATE segment SET normalizer_version = ?1 WHERE id = ?2")?;
            for (id, kind, raw, old, lang, role) in rows {
                if only_containing.is_some_and(|terms| !terms.iter().any(|t| raw.contains(t))) {
                    continue;
                }
                let kind = SegmentKind::parse(&kind)?;
                let lang = Lang::from_code(&lang).unwrap_or(Lang::Zh);
                let spoken = spoken_for(
                    kind,
                    &raw,
                    lang,
                    role.and_then(|id| roles.get(&id)).unwrap_or(&lexicon),
                );
                if spoken == old {
                    bump.execute(params![NORMALIZER_VERSION, id])?;
                } else {
                    update.execute(params![
                        spoken,
                        SegmentStatus::Stale.as_str(),
                        NORMALIZER_VERSION,
                        id
                    ])?;
                    changed += 1;
                }
            }
        }
        Ok(changed)
    }
}

fn check_version(conn: &Connection) -> Result<(), ProjectError> {
    let version: u32 = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .map_err(|e| match ProjectError::from(e) {
            ProjectError::PermissionDenied => ProjectError::PermissionDenied,
            ProjectError::Corrupt(m) => ProjectError::Corrupt(m),
            other => ProjectError::Corrupt(format!("读不到表结构版本：{other}")),
        })?;
    if version > SCHEMA_VERSION {
        return Err(ProjectError::SchemaTooNew);
    }
    Ok(())
}
