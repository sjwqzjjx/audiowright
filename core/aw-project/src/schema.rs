// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! project.sqlite 表结构（设计 §5.4，M1 子集；以后加列走迁移）。

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, OpenFlags, params};

use crate::ProjectError;

/// 当前表结构版本。v1：M1-② 导入与项目库；v2：M1-③ 渲染列与任务表；
/// v3：书的“建完”标记；v4：句子的内容版本号 rev（渲染结果写回时比对）和合成时的模型档位；
/// v5：M2 选角（句子的情绪、强度、说话人锁定，角色扩展列，选角任务与草稿表）；
/// v6：草稿角色的“互为别名”合并建议；
/// v7：M2 多声音（单句换声音、按书累计的云端花费与上限，单位微元 = 百万分之一元）；
/// v8：书的朗读模式（单人 / 多人）与云端选角首次发送确认过的主机名；
/// v9：选角计划版本，原文或范围变化后禁止复用旧草稿和游标；
/// v10：选角按章失效（章的选角版本号 + 待补跑的章），改一句不再作废整本选角。
/// v11：永久文本身份、编辑历史、场景锚点、表演与角色词典、选角缓存。
/// v12：渲染修订下限、审核版本和跨重启的云端核账记录。兼容已打开的 v11 开发工程。
/// v13：编辑历史按字节数封顶（每步记字节数、超限说明），撤销恢复的音频交给渲染器按当前配置复核。
/// v14：按音频缓存键保存产物清单。旧成品保留，无法从当前设置反推当时的声音修订和参数。
/// v15：声音事件绑定永久句子标识，工程内仅保存素材摘要和混音设置。
/// v16：切换模型档位的历史步骤同时记下切换前后的偏好，撤销 / 重做时一起还原。
/// v17：全书角色档案；选角草稿引用档案编号，进度按章独立。
pub const SCHEMA_VERSION: u32 = 17;

/// 另一条连接正在写时最多等这么久，而不是立刻报“database is locked”。
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub const DB_FILE: &str = "project.sqlite";

/// v1 建表语句。新建项目先建 v1 再走迁移，保证新旧项目表结构一致。
const SCHEMA_V1: &str = "
CREATE TABLE schema_version (version INTEGER NOT NULL);
CREATE TABLE book (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    author TEXT,
    language TEXT NOT NULL,
    structure TEXT NOT NULL,
    cover_path TEXT,
    source_path TEXT NOT NULL,
    normalizer_version INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    settings_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE volume (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES book(id),
    idx INTEGER NOT NULL,
    title TEXT NOT NULL,
    cover_path TEXT
);
CREATE TABLE chapter (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES book(id),
    volume_id INTEGER REFERENCES volume(id),
    idx INTEGER NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    narrate INTEGER NOT NULL,
    source_ref TEXT,
    char_count INTEGER NOT NULL,
    est_duration_ms INTEGER NOT NULL,
    status TEXT NOT NULL
);
CREATE TABLE character (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES book(id),
    name TEXT NOT NULL,
    voice_id TEXT,
    line_count INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE segment (
    id INTEGER PRIMARY KEY,
    chapter_id INTEGER NOT NULL REFERENCES chapter(id),
    idx INTEGER NOT NULL,
    para_idx INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text_raw TEXT NOT NULL,
    text_spoken TEXT NOT NULL,
    spoken_override INTEGER NOT NULL DEFAULT 0,
    lang TEXT NOT NULL,
    character_id INTEGER REFERENCES character(id),
    pause_ms INTEGER,
    render_key TEXT,
    status TEXT NOT NULL,
    confidence REAL NOT NULL DEFAULT 1.0,
    normalizer_version INTEGER NOT NULL
);
CREATE TABLE lexicon (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES book(id),
    term TEXT NOT NULL,
    reading TEXT NOT NULL,
    UNIQUE (book_id, term)
);
CREATE INDEX segment_chapter_idx ON segment (chapter_id, idx);
CREATE INDEX chapter_book_idx ON chapter (book_id, idx);
";

/// 同一进程的多个连接共用、但不许别的进程同时打开的 SQLite 文件层。WAL 的共享索引（-shm）
/// 默认用内存映射，外置盘被强行拔掉后一访问就 SIGBUS，整个 App 崩溃；用它时索引放在进程内存里，
/// 磁盘没了只会得到读写错误。磁盘上的格式不变，旧版本照常能打开。
const IN_PROCESS_VFS: &str = "unix-excl";

/// 打开工程库的可写连接。
pub fn open_database(path: &Path, flags: OpenFlags) -> Result<Connection, ProjectError> {
    open_probed(path, flags, |conn| {
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
    })
}

fn open_probed(
    path: &Path,
    flags: OpenFlags,
    probe: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> Result<Connection, ProjectError> {
    let conn = Connection::open_with_flags_and_vfs(path, flags, IN_PROCESS_VFS)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // 读一次就会拿到进程锁，之后本进程的连接都用内存里的索引
    match probe(&conn) {
        // 有的网络盘不支持这种锁：退回默认方式，由 SQLite 按文件系统选锁
        Err(e) if e.sqlite_error_code() == Some(ErrorCode::SystemIoFailure) => {
            Ok(Connection::open_with_flags(path, flags)?)
        }
        r => r.map(|()| conn).map_err(Into::into),
    }
}

/// 打开连接后的通用设置：WAL、synchronous=NORMAL、外键。
pub fn configure(conn: &Connection) -> Result<(), ProjectError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(())
}

/// v1 → v2：书的种子与默认声音、句子的渲染列、渲染任务表。
const MIGRATE_V2: &str = "
ALTER TABLE book ADD COLUMN book_seed INTEGER;
ALTER TABLE book ADD COLUMN default_voice_id TEXT;
ALTER TABLE segment ADD COLUMN nonce INTEGER NOT NULL DEFAULT 0;
ALTER TABLE segment ADD COLUMN model_id TEXT;
ALTER TABLE segment ADD COLUMN duration_ms INTEGER;
ALTER TABLE segment ADD COLUMN error TEXT;
ALTER TABLE segment ADD COLUMN rendered_at INTEGER;
CREATE TABLE render_job (
    id INTEGER PRIMARY KEY,
    chapter_id INTEGER NOT NULL REFERENCES chapter(id),
    priority INTEGER NOT NULL,
    enqueued_at INTEGER NOT NULL,
    state TEXT NOT NULL
);
CREATE INDEX segment_render_key_idx ON segment (render_key);
CREATE INDEX render_job_state_idx ON render_job (state, priority);
";

/// v2 → v3：建项目最后一步才把 import_complete 置 1。迁移前已有的项目都是建完的，默认 1。
const MIGRATE_V3: &str = "ALTER TABLE book ADD COLUMN import_complete INTEGER NOT NULL DEFAULT 1;";

/// v3 → v4：句子内容每变一次 rev + 1，渲染器提交请求时记下 rev，写回时不同就丢弃结果；
/// model_profile 记合成时的首选模型档位（进缓存键），换档位时据此置过时。
const MIGRATE_V4: &str = "
ALTER TABLE segment ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
ALTER TABLE segment ADD COLUMN model_profile TEXT;
";

/// v4 → v5：选角。`character.voice_id` v1 已有。草稿随句子删除级联删除（改文字会删句重建）。
const MIGRATE_V5: &str = "
ALTER TABLE segment ADD COLUMN emotion TEXT;
ALTER TABLE segment ADD COLUMN intensity REAL;
ALTER TABLE segment ADD COLUMN speaker_locked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE character ADD COLUMN aliases_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE character ADD COLUMN gender TEXT;
ALTER TABLE character ADD COLUMN age TEXT;
ALTER TABLE character ADD COLUMN description TEXT;
ALTER TABLE character ADD COLUMN is_narrator INTEGER NOT NULL DEFAULT 0;
UPDATE character SET is_narrator = 1 WHERE id IN
    (SELECT MIN(id) FROM character WHERE name = '旁白' GROUP BY book_id);
CREATE TABLE casting_job (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL UNIQUE REFERENCES book(id),
    state TEXT NOT NULL,
    engine TEXT NOT NULL,
    scope TEXT NOT NULL,
    cursor_chapter INTEGER,
    cursor_batch INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    started_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE casting_draft (
    segment_id INTEGER PRIMARY KEY REFERENCES segment(id) ON DELETE CASCADE,
    speaker_name TEXT,
    emotion TEXT NOT NULL,
    intensity REAL NOT NULL,
    confidence REAL NOT NULL,
    rule_candidate TEXT,
    batch_no INTEGER NOT NULL
);
CREATE TABLE casting_draft_character (
    name TEXT PRIMARY KEY,
    aliases_json TEXT NOT NULL DEFAULT '[]',
    gender TEXT NOT NULL,
    age TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    first_seen_segment INTEGER
);
";

/// v6：草稿角色记下 LLM 给出的“互为别名”合并建议（审核面板和续跑都要从库里读回）。
const MIGRATE_V6: &str = "
ALTER TABLE casting_draft_character ADD COLUMN merge_into_json TEXT NOT NULL DEFAULT '[]';
";

/// v6 → v7：单句换声音；云端花费（累计与上限，NULL 表示不设上限）。
const MIGRATE_V7: &str = "
ALTER TABLE segment ADD COLUMN voice_override TEXT;
ALTER TABLE book ADD COLUMN cloud_spent_micro INTEGER NOT NULL DEFAULT 0;
ALTER TABLE book ADD COLUMN cloud_limit_micro INTEGER;
";

/// v7 → v8：朗读模式默认单人；已有非旁白角色说话的书（选过角）记为多人。
const MIGRATE_V8: &str = "
ALTER TABLE book ADD COLUMN narration_mode TEXT NOT NULL DEFAULT 'single';
ALTER TABLE book ADD COLUMN casting_consent_host TEXT;
UPDATE book SET narration_mode = 'multi' WHERE id IN (
    SELECT k.book_id FROM character k JOIN segment s ON s.character_id = k.id
    WHERE k.is_narrator = 0 AND s.kind = 'Dialogue');
";

/// v9 → v10：章的选角版本号（正文或朗读开关变化时 + 1，拒绝该章在飞的旧批结果）；
/// 已跑过却被改动、需要整章补跑的章。
const MIGRATE_V10: &str = "
ALTER TABLE chapter ADD COLUMN casting_epoch INTEGER NOT NULL DEFAULT 0;
CREATE TABLE casting_redo_chapter (
    chapter_id INTEGER PRIMARY KEY REFERENCES chapter(id) ON DELETE CASCADE
);
";

/// 开发中的工程可能被降过版本号重新迁移，已有的列不重复加。
pub(crate) fn add_column(
    tx: &Connection,
    table: &str,
    column: &str,
    ty: &str,
) -> Result<(), ProjectError> {
    let exists = tx
        .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
        .exists(params![table, column])?;
    if !exists {
        tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty};"))?;
    }
    Ok(())
}

/// v12 → v13：每步历史的字节数（按字节封顶）、最近一次超限说明、待复核的恢复音频。
fn migrate_v13(tx: &Connection) -> Result<(), ProjectError> {
    for (table, column, ty) in [
        ("edit_log", "bytes", "INTEGER NOT NULL DEFAULT 0"),
        ("edit_state", "notice", "TEXT"),
    ] {
        add_column(tx, table, column, ty)?;
    }
    tx.execute_batch(MIGRATE_V13)?;
    Ok(())
}

const MIGRATE_V13: &str = "
UPDATE edit_log SET bytes = (SELECT coalesce(sum(length(CAST(prior AS BLOB))), 0)
    + coalesce(sum(length(CAST(subsequent AS BLOB))), 0)
    FROM edit_delta WHERE edit_id = edit_log.id);
CREATE TABLE IF NOT EXISTS ready_check (
    segment_id INTEGER PRIMARY KEY REFERENCES segment(id) ON DELETE CASCADE
);
";

pub fn create_schema(conn: &Connection) -> Result<(), ProjectError> {
    conn.execute_batch(SCHEMA_V1)?;
    conn.execute("INSERT INTO schema_version (version) VALUES (1)", [])?;
    migrate(conn)
}

/// 按顺序把旧表结构迁到当前版本（一个事务）。已是当前版本时什么都不做。
pub fn migrate(conn: &Connection) -> Result<(), ProjectError> {
    let version: u32 = conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if version < 2 {
        tx.execute_batch(MIGRATE_V2)?;
        tx.execute(
            "UPDATE book SET book_seed = ?1 WHERE book_seed IS NULL",
            params![seed_to_sql(new_book_seed())],
        )?;
    }
    if version < 3 {
        tx.execute_batch(MIGRATE_V3)?;
    }
    if version < 4 {
        tx.execute_batch(MIGRATE_V4)?;
    }
    if version < 5 {
        tx.execute_batch(MIGRATE_V5)?;
    }
    if version < 6 {
        tx.execute_batch(MIGRATE_V6)?;
    }
    if version < 7 {
        tx.execute_batch(MIGRATE_V7)?;
    }
    if version < 8 {
        tx.execute_batch(MIGRATE_V8)?;
    }
    if version < 9 {
        // 旧任务没有记录期间是否编辑过正文，不能把当前文本当成它们的原始输入。
        tx.execute_batch(
            "ALTER TABLE casting_job ADD COLUMN plan_version INTEGER NOT NULL DEFAULT 0;",
        )?;
        crate::casting_store::expire_plan(&tx, crate::casting_store::UPGRADE_EXPIRED)?;
    }
    if version < 10 {
        tx.execute_batch(MIGRATE_V10)?;
    }
    if version < 11 {
        if !tx
            .prepare("SELECT 1 FROM pragma_table_info('segment') WHERE name='text_uid'")?
            .exists([])?
        {
            tx.execute_batch(include_str!("identity.sql"))?;
        }
        tx.execute_batch(include_str!("editing.sql"))?;
        tx.execute_batch(include_str!("casting_cache.sql"))?;
    }
    if version < 12 {
        tx.execute_batch(include_str!("safeguards.sql"))?;
    }
    if version < 13 {
        migrate_v13(&tx)?;
    }
    if version < 14 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS render_manifest (
                render_key TEXT PRIMARY KEY,
                key_version INTEGER NOT NULL,
                voice_id TEXT NOT NULL,
                voice_revision INTEGER NOT NULL,
                reference_fingerprint TEXT,
                model_profile TEXT NOT NULL,
                model_id TEXT NOT NULL,
                engine TEXT NOT NULL,
                language TEXT NOT NULL,
                seed INTEGER NOT NULL,
                style TEXT
            ) WITHOUT ROWID;",
        )?;
    }
    if version < 15 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS mix_event (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chapter_id INTEGER NOT NULL REFERENCES chapter(id),
            start_uid TEXT NOT NULL, end_uid TEXT NOT NULL,
            config TEXT NOT NULL CHECK(length(config) <= 8192 AND json_valid(config))
        );
        CREATE INDEX IF NOT EXISTS mix_by_chapter ON mix_event(chapter_id);",
        )?;
    }
    if version < 16 {
        for column in ["settings_before", "settings_after"] {
            add_column(&tx, "edit_log", column, "TEXT")?;
        }
    }
    if version < 17 {
        crate::casting_progress::migrate_v17(&tx)?;
    }
    tx.execute("UPDATE schema_version SET version = ?1", [SCHEMA_VERSION])?;
    tx.commit()?;
    Ok(())
}

/// 建书时随机生成的种子（非 0）。用标准库每进程随机的哈希密钥，不引入随机数依赖。
pub fn new_book_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    RandomState::new().hash_one(nanos).max(1)
}

/// SQLite 只有有符号整数，种子按位存成 i64。
pub fn seed_to_sql(seed: u64) -> i64 {
    i64::from_ne_bytes(seed.to_ne_bytes())
}

pub fn seed_from_sql(v: i64) -> u64 {
    u64::from_ne_bytes(v.to_ne_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 有的网络盘不支持进程独占锁，第一次读就报 I/O 错误：退回默认方式，照常读写。
    #[test]
    fn falls_back_when_the_exclusive_lock_is_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let io_error = |code| rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None);
        let conn = open_probed(&path, flags, |_| Err(io_error(rusqlite::ffi::SQLITE_IOERR)))
            .expect("应当退回默认方式");
        configure(&conn).unwrap();
        conn.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
            .unwrap();
        assert!(dir.path().join("a.sqlite-shm").exists(), "仍在用独占方式");
        drop(conn);
        // 其他错误照常报出来，不换方式重试
        let corrupt = open_probed(&path, flags, |_| {
            Err(io_error(rusqlite::ffi::SQLITE_CORRUPT))
        });
        assert!(matches!(corrupt, Err(ProjectError::Corrupt(_))));
    }
}
