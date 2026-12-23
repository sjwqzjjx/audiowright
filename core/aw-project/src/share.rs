// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 分享时只读取当前书的编辑结果。重建表和索引，避免原库空闲页、日志及未来新增列泄露。

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, params_from_iter};

use crate::schema::{DB_FILE, create_schema};
use crate::{Project, ProjectError};

fn invalid_path() -> ProjectError {
    ProjectError::Invalid("请使用当前项目和真实目录，不能通过链接分享。".into())
}

fn directory(path: &Path) -> Result<PathBuf, ProjectError> {
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        // macOS 的系统临时目录入口本身是链接。
        if cfg!(target_os = "macos") && matches!(part.to_str(), Some("/var" | "/tmp")) {
            continue;
        }
        if !part.symlink_metadata()?.is_dir() {
            return Err(invalid_path());
        }
    }
    Ok(path.canonicalize()?)
}

fn check_files(source: &Path) -> Result<(), ProjectError> {
    for name in [
        DB_FILE,
        "project.sqlite-wal",
        "project.sqlite-shm",
        "project.sqlite-journal",
    ] {
        let meta = match source.join(name).symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if name != DB_FILE && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if !meta.is_file() {
            return Err(invalid_path());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(invalid_path());
        }
    }
    Ok(())
}

impl Project {
    /// 外层负责在私有临时目录组装分享包。源端只使用已打开的连接，不按外部路径另开数据库。
    pub fn export_share_snapshot(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<(), ProjectError> {
        let source = directory(source)?;
        let parent = directory(destination.parent().ok_or_else(invalid_path)?)?;
        if source != directory(self.path())? || parent.starts_with(&source) {
            return Err(invalid_path());
        }
        check_files(&source)?;
        let dest = parent.join(destination.file_name().ok_or_else(invalid_path)?);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dest)?;
        let result = self.write_share(&dest);
        if result.is_err() {
            let _ = fs::remove_dir_all(&dest);
        }
        result
    }

    fn write_share(&self, destination: &Path) -> Result<(), ProjectError> {
        let flags = OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut output = Connection::open_with_flags(destination.join(DB_FILE), flags)?;
        output.pragma_update(None, "foreign_keys", "ON")?;
        create_schema(&output)?;
        let snapshot = self.conn.unchecked_transaction()?;
        let target = output.transaction()?;
        for &(table, columns, scope) in SHARED_TABLES {
            copy_rows(&snapshot, &target, self.book_id, table, columns, scope)?;
        }
        snapshot.commit()?;
        target.commit()?;
        output.close().map_err(|(_, e)| ProjectError::from(e))
    }
}

const CHAPTERS: &str = "chapter_id IN (SELECT id FROM chapter WHERE book_id=?1)";
const SHARED_TABLES: &[(&str, &str, &str)] = &[
    (
        "book",
        "id,title,author,language,structure,source_path,normalizer_version,created_at,updated_at,
        book_seed,default_voice_id,narration_mode",
        "id=?1 AND import_complete=1",
    ),
    ("volume", "id,book_id,idx,title", "book_id=?1"),
    (
        "chapter",
        "id,book_id,volume_id,idx,title,kind,narrate,char_count,est_duration_ms,status",
        "book_id=?1",
    ),
    (
        "character",
        "id,book_id,name,voice_id,line_count,aliases_json,gender,age,description,is_narrator",
        "book_id=?1",
    ),
    (
        "segment",
        "id,chapter_id,idx,para_idx,kind,text_raw,text_spoken,spoken_override,lang,character_id,
        pause_ms,status,confidence,normalizer_version,nonce,rev,emotion,intensity,speaker_locked,
        voice_override,text_uid,para_uid,text_version,emotion_locked,performance,base_intensity,
        speaker_source,emotion_source",
        CHAPTERS,
    ),
    (
        "mix_event",
        "id,chapter_id,start_uid,end_uid,config",
        CHAPTERS,
    ),
    ("lexicon", "id,book_id,term,reading", "book_id=?1"),
    (
        "voice_rule",
        "id,character_id,term,reading",
        "character_id IN (SELECT id FROM character WHERE book_id=?1)",
    ),
    (
        "scene",
        "id,chapter_id,start_uid,place,moment,people,locked",
        CHAPTERS,
    ),
    (
        "anchor",
        "id,chapter_id,name,start_uid,end_uid,start_offset,end_offset,degraded",
        CHAPTERS,
    ),
];

/// 表名、列名和筛选条件全部来自上面的常量，正文和用户输入只通过绑定参数写入。
fn copy_rows(
    source: &Connection,
    target: &Connection,
    book: i64,
    table: &str,
    columns: &str,
    scope: &str,
) -> Result<(), ProjectError> {
    let fields: Vec<_> = columns.split(',').map(str::trim).collect();
    let projection = fields
        .iter()
        .map(|&field| match field {
            "source_path" => "''".to_owned(),
            "status" => "'Pending'".to_owned(),
            // 只保留声音标识，不能把接口地址或本机文件路径当作声音随项目传递。
            "default_voice_id" | "voice_id" | "voice_override" => format!(
                "CASE WHEN length({field}) BETWEEN 1 AND 512 AND instr({field},char(0))=0
             AND {field} NOT GLOB '*[^a-zA-Z0-9_.:-]*' THEN {field} END"
            ),
            _ => field.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(",");
    let mut query = source.prepare(&format!("SELECT {projection} FROM {table} WHERE {scope}"))?;
    let placeholders = vec!["?"; fields.len()].join(",");
    let mut insert = target.prepare(&format!(
        "INSERT INTO {table} ({columns}) VALUES ({placeholders})"
    ))?;
    let mut rows = query.query([book])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let values = (0..fields.len())
            .map(|i| row.get_ref(i))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        count += insert.execute(params_from_iter(values))?;
    }
    if table == "book" && count != 1 {
        return Err(ProjectError::Corrupt("未找到完整的书籍记录".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use crate::{CreateOptions, Project, SegmentStatus, Structure, create_project};

    fn fixture(root: &Path) -> Project {
        let text = root.join("原书.txt");
        fs::write(
            &text,
            "第一章 开始\n　　这里是正文。\n第二章 后记\n　　再见。\n",
        )
        .unwrap();
        let book = aw_import::open_source(&text).unwrap();
        let path = root.join("原书.awproj");
        create_project(
            &book,
            &path,
            &CreateOptions {
                structure: Structure::Flat,
                language: None,
            },
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        Project::open(&path).unwrap()
    }

    #[test]
    fn opens_clean_snapshot_with_wal_edits_and_without_private_bytes() {
        let root = tempfile::tempdir().unwrap();
        let p = fixture(root.path());
        let dest = root.path().join("副本.awproj");
        p.conn.execute_batch(r#"
            PRAGMA wal_autocheckpoint=0;
            UPDATE book SET source_path='/Users/secret-path/source', cover_path='/Users/secret-path/cover',
                settings_json='{"api":"https://secret-endpoint"}', casting_consent_host='secret-host',
                cloud_spent_micro=12345, cloud_limit_micro=99999, default_voice_id='qwen3:vivian';
            UPDATE chapter SET source_ref='/Users/secret-path/chapter';
            UPDATE segment SET text_spoken='已在 WAL 提交的朗读稿', spoken_override=1, status='Ready',
                render_key='secret-cache', error='secret-error', model_profile='secret-profile';
            INSERT INTO cloud_charge(book_id,render_key,chars,micro) VALUES(1,'secret-charge',1,20);
            INSERT INTO casting_result_cache VALUES('one','two','secret-response','four',5);
            INSERT INTO edit_log(label) VALUES('secret-history');
            CREATE TABLE new_private_data(token TEXT);
            INSERT INTO new_private_data VALUES('secret-token');
        "#).unwrap();
        assert!(p.path().join("project.sqlite-wal").exists());
        p.export_share_snapshot(p.path(), &dest).unwrap();
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
        let bytes = fs::read(dest.join("project.sqlite")).unwrap();
        assert!(!bytes.windows(7).any(|w| w == b"secret-"));
        let copy = Project::open(&dest).unwrap();
        assert_eq!(
            copy.summary().unwrap().segment_count,
            p.summary().unwrap().segment_count
        );
        assert_eq!(copy.referenced_voice_ids().unwrap(), ["qwen3:vivian"]);
        let s = &copy.segments(copy.chapters().unwrap()[0].id, 0, 1).unwrap()[0];
        assert_eq!(s.text_spoken, "已在 WAL 提交的朗读稿");
        assert_eq!(s.status, SegmentStatus::Pending);
        assert!(copy.book().unwrap().source_path.is_empty());
        assert!(copy.book().unwrap().cover_path.is_none());
        assert_eq!(copy.cloud_spend().unwrap().spent_micro, 0);
        assert_eq!(copy.cloud_spend().unwrap().limit_micro, None);
        assert_eq!(p.cloud_spend().unwrap().spent_micro, 12345);
        assert!(copy.book_setting("api").unwrap().is_none());
        assert!(p.book_setting("api").unwrap().is_some());
        assert!(p.export_share_snapshot(p.path(), &dest).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn rejects_linked_project_database_and_wrong_source() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let p = fixture(root.path());
        let dest = root.path().join("副本.awproj");
        let alias = root.path().join("别名.awproj");
        symlink(p.path(), &alias).unwrap();
        assert!(p.export_share_snapshot(&alias, &dest).is_err());
        assert!(p.export_share_snapshot(root.path(), &dest).is_err());
        let db = p.path().join("project.sqlite");
        let outside = root.path().join("外部数据库");
        fs::rename(&db, &outside).unwrap();
        symlink(&outside, &db).unwrap();
        assert!(p.export_share_snapshot(p.path(), &dest).is_err());
        assert!(!dest.exists());
    }
}
