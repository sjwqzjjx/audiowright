// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按书保存的设置（book.settings_json 里的键）：读写往返、互不覆盖、只读连接可读、键名校验。

mod common;

use aw_project::Project;
use serde_json::json;

#[test]
fn settings_round_trip_and_keep_other_keys() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    assert_eq!(p.book_setting("export").unwrap(), None);
    p.set_book_setting("export", &json!({"loudness": "acx", "n": 1}))
        .unwrap();
    p.set_book_setting("other", &json!("x")).unwrap();
    p.set_book_setting("export", &json!({"loudness": "podcast"}))
        .unwrap();
    assert_eq!(
        p.book_setting("export").unwrap(),
        Some(json!({"loudness": "podcast"}))
    );
    assert_eq!(p.book_setting("other").unwrap(), Some(json!("x")));
    drop(p);
    let r = Project::open_read_only(&path).unwrap();
    assert_eq!(
        r.book_setting("export").unwrap(),
        Some(json!({"loudness": "podcast"}))
    );
}

#[test]
fn rejects_bad_keys() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    for key in ["", "a.b", "a\"b", "$", "a[0]"] {
        assert!(p.set_book_setting(key, &json!(1)).is_err(), "{key}");
        assert!(p.book_setting(key).is_err(), "{key}");
    }
}

#[test]
fn string_values_keep_their_type() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), common::SAMPLE);
    let p = Project::open(&path).unwrap();
    p.set_book_setting("s", &json!("123")).unwrap();
    assert_eq!(p.book_setting("s").unwrap(), Some(json!("123")));
}
