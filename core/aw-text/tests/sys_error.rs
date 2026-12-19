// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 系统错误转中文：界面上不出现 “os error”。

use std::io;

use aw_text::sys_error::{StorageFault, io_message, storage_fault};

#[test]
fn disk_full_is_storage_full() {
    let e = io::Error::from_raw_os_error(28); // ENOSPC
    assert_eq!(storage_fault(&e), Some(StorageFault::Full));
    let m = io_message(&e);
    assert!(m.contains("磁盘空间不足"), "{m}");
    assert!(!m.contains("os error"), "{m}");
}

#[test]
fn eio_readonly_missing_and_denied_are_unavailable() {
    for code in [5, 30, 2, 13, 6, 19] {
        let e = io::Error::from_raw_os_error(code);
        assert_eq!(
            storage_fault(&e),
            Some(StorageFault::Unavailable),
            "errno {code}"
        );
        let m = io_message(&e);
        assert!(!m.contains("os error"), "{m}");
    }
}

#[test]
fn other_os_errors_are_chinese_without_os_error() {
    for code in [1, 4, 9, 12, 22, 24, 35, 60, 63, 66] {
        let m = io_message(&io::Error::from_raw_os_error(code));
        assert!(!m.contains("os error"), "errno {code}: {m}");
        assert!(!m.is_ascii(), "errno {code} 没转中文：{m}");
    }
    assert_eq!(storage_fault(&io::Error::from_raw_os_error(22)), None);
}

#[test]
fn custom_messages_pass_through() {
    let e = io::Error::other("采样率为 0");
    assert_eq!(io_message(&e), "采样率为 0");
    assert_eq!(storage_fault(&e), None);
}
