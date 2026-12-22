// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

mod common;

use aw_project::{CloudOutcome, Project};

#[test]
fn interrupted_request_survives_reset_reopen_and_stale_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let id = p.reserve_cloud_request("key", 12, 17).unwrap();
    let observer = Project::open(&path).unwrap();
    assert!(observer.pending_cloud_charges().unwrap().is_empty());
    assert!(observer.resolve_cloud_charge(&id, false).is_err());
    assert!(observer.reserve_cloud_request("key", 1, 1).is_err());
    drop(p);
    observer.recover_cloud_requests().unwrap();
    observer.reset_cloud_spent().unwrap();
    let p = Project::open(&path).unwrap();
    let rows = p.pending_cloud_charges().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(
        (rows[0].chars, rows[0].micro, rows[0].charged),
        (12, 17, false)
    );
    p.resolve_cloud_charge(&id, true).unwrap();
    assert!(observer.resolve_cloud_charge(&id, true).is_err());
    let next = p.reserve_cloud_request("key", 1, 2).unwrap();
    p.finish_cloud_request(&next, CloudOutcome::Unknown)
        .unwrap();
    assert!(observer.resolve_cloud_charge(&id, false).is_err());
    p.resolve_cloud_charge(&next, false).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 17);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
}

#[test]
fn cache_failure_keeps_lock_and_never_bills_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let id = p.reserve_cloud_request("key", 2, 9).unwrap();
    p.finish_cloud_request(&id, CloudOutcome::CacheFailed)
        .unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 9);
    let p = Project::open(&path).unwrap();
    assert!(p.pending_cloud_charges().unwrap()[0].charged);
    assert!(p.reserve_cloud_request("key", 1, 1).is_err());
    assert!(p.resolve_cloud_charge(&id, false).is_err());
    p.resolve_cloud_charge(&id, true).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 9);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
}

#[test]
fn failed_reconciliation_rolls_back_both_spend_and_unlock() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    let id = p.reserve_cloud_request("key", 3, 7).unwrap();
    p.finish_cloud_request(&id, CloudOutcome::Unknown).unwrap();
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_spend BEFORE UPDATE OF cloud_spent_micro ON book
        BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .unwrap();
    assert!(p.resolve_cloud_charge(&id, true).is_err());
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 0);
    assert_eq!(p.pending_cloud_charges().unwrap().len(), 1);
    db.execute_batch("DROP TRIGGER no_spend;").unwrap();
    p.resolve_cloud_charge(&id, true).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 7);
}

#[test]
fn v12_installs_billing_once_and_edit_history_cannot_rewind_it() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let db = rusqlite::Connection::open(path.join("project.sqlite")).unwrap();
    db.execute_batch("DROP TABLE cloud_charge; UPDATE schema_version SET version=10;")
        .unwrap();
    let p = Project::open(&path).unwrap();
    let id = p.reserve_cloud_request("key", 4, 11).unwrap();
    p.finish_cloud_request(&id, CloudOutcome::Unknown).unwrap();
    p.set_default_voice_id(Some("volc:test")).unwrap();
    p.replay_edit(p.edit_revision().unwrap(), false).unwrap();
    assert_eq!(p.pending_cloud_charges().unwrap()[0].id, id);
    p.resolve_cloud_charge(&id, true).unwrap();
    p.replay_edit(p.edit_revision().unwrap(), true).unwrap();
    drop(p);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.cloud_spend().unwrap().spent_micro, 11);
    assert!(p.pending_cloud_charges().unwrap().is_empty());
    assert_eq!(
        db.query_row("SELECT version FROM schema_version", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        aw_project::SCHEMA_VERSION
    );
}
