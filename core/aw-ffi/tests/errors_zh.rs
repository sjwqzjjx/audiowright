// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 跨段 I-2：导出、项目读写的系统错误在界面上是中文，不出现 “os error”。

use std::io;

use aw_ffi::{ExportError, ProjectError};

fn message(e: &impl std::fmt::Display) -> String {
    e.to_string()
}

#[test]
fn export_disk_full_is_chinese() {
    let e = ExportError::from(io::Error::from_raw_os_error(28));
    let m = message(&e);
    assert!(m.contains("磁盘空间不足"), "{m}");
    assert!(!m.contains("os error"), "{m}");

    let e = ExportError::from(aw_export::ExportError::Io(io::Error::from_raw_os_error(5)));
    let m = message(&e);
    assert!(m.contains("存放位置不可用"), "{m}");
    assert!(!m.contains("os error"), "{m}");
}

#[test]
fn project_io_errors_are_chinese() {
    let e = ProjectError::from(aw_project::ProjectError::from(
        io::Error::from_raw_os_error(28),
    ));
    assert!(message(&e).contains("磁盘空间不足"), "{e}");
    let e = ProjectError::from(aw_project::ProjectError::from(
        io::Error::from_raw_os_error(30),
    ));
    assert!(message(&e).contains("存放位置不可用"), "{e}");
    let e = ProjectError::from(aw_project::ProjectError::from(
        io::Error::from_raw_os_error(24),
    ));
    assert!(!message(&e).contains("os error"), "{e}");
}
