// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 系统 I/O 错误转成可以直接显示的中文，并区分“存放位置不可用”这类环境级错误。
//! 界面上不出现 “No space left on device (os error 28)” 这种英文系统信息。

use std::io;

/// 存放位置的环境级故障：不是某一句、某个文件的问题，重试单句没用，要用户处理后再继续。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFault {
    /// 磁盘满或超出配额。
    Full,
    /// 外置盘断开、卷只读、目录没了、没有写权限、读写硬件错误。
    Unavailable,
}

pub const STORAGE_FULL_MESSAGE: &str = "磁盘空间不足：存放位置所在的磁盘已满，请腾出空间后点“重试”";
pub const STORAGE_UNAVAILABLE_MESSAGE: &str =
    "存放位置不可用（外置盘已断开？）：请确认磁盘已连接并且可以写入，然后点“重试”";

// macOS errno
const EPERM: i32 = 1;
const ENOENT: i32 = 2;
const EINTR: i32 = 4;
const EIO: i32 = 5;
const ENXIO: i32 = 6;
const EBADF: i32 = 9;
const ENOMEM: i32 = 12;
const EACCES: i32 = 13;
const EEXIST: i32 = 17;
const EXDEV: i32 = 18;
const ENODEV: i32 = 19;
const ENOTDIR: i32 = 20;
const EISDIR: i32 = 21;
const EINVAL: i32 = 22;
const EMFILE: i32 = 24;
const EFBIG: i32 = 27;
const ENOSPC: i32 = 28;
const EROFS: i32 = 30;
const EAGAIN: i32 = 35;
const ETIMEDOUT: i32 = 60;
const ENAMETOOLONG: i32 = 63;
const ENOTEMPTY: i32 = 66;
const EDQUOT: i32 = 69;
const ESTALE: i32 = 70;

/// 判断是不是存放位置的环境级故障。
pub fn storage_fault(e: &io::Error) -> Option<StorageFault> {
    if let Some(code) = e.raw_os_error() {
        return match code {
            ENOSPC | EDQUOT => Some(StorageFault::Full),
            EIO | ENXIO | ENODEV | EROFS | ENOENT | EACCES | ESTALE => {
                Some(StorageFault::Unavailable)
            }
            _ => None,
        };
    }
    if e.get_ref().is_some() {
        return None;
    }
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Some(StorageFault::Full),
        io::ErrorKind::ReadOnlyFilesystem
        | io::ErrorKind::NotFound
        | io::ErrorKind::PermissionDenied
        | io::ErrorKind::StaleNetworkFileHandle => Some(StorageFault::Unavailable),
        _ => None,
    }
}

/// 环境级故障对应的中文提示。
pub fn storage_message(fault: StorageFault) -> &'static str {
    match fault {
        StorageFault::Full => STORAGE_FULL_MESSAGE,
        StorageFault::Unavailable => STORAGE_UNAVAILABLE_MESSAGE,
    }
}

/// I/O 错误的中文说明。我们自己构造的错误（带中文信息）原样返回。
pub fn io_message(e: &io::Error) -> String {
    if let Some(fault) = storage_fault(e) {
        return storage_message(fault).to_string();
    }
    if let Some(code) = e.raw_os_error() {
        return errno_message(code);
    }
    if e.get_ref().is_some() {
        return e.to_string();
    }
    kind_message(e.kind()).to_string()
}

fn errno_message(code: i32) -> String {
    let text = match code {
        EPERM => "没有权限执行这个操作",
        EINTR => "操作被中断，请重试",
        EBADF => "文件句柄无效",
        ENOMEM => "内存不足",
        EEXIST => "文件已经存在",
        EXDEV => "不能跨磁盘移动文件",
        ENOTDIR => "路径里有一项不是文件夹",
        EISDIR => "这是一个文件夹，不是文件",
        EINVAL => "参数无效",
        EMFILE => "同时打开的文件太多，请关闭一些程序后重试",
        EFBIG => "文件太大",
        EAGAIN => "资源暂时不可用，请稍后重试",
        ETIMEDOUT => "操作超时，请重试",
        ENAMETOOLONG => "文件名太长",
        ENOTEMPTY => "文件夹不是空的",
        _ => return format!("系统错误（代码 {code}）"),
    };
    text.to_string()
}

fn kind_message(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::AlreadyExists => "文件已经存在",
        io::ErrorKind::Interrupted => "操作被中断，请重试",
        io::ErrorKind::TimedOut => "操作超时，请重试",
        io::ErrorKind::UnexpectedEof => "文件不完整（意外结束）",
        io::ErrorKind::InvalidData => "数据格式不对",
        io::ErrorKind::InvalidInput => "参数无效",
        io::ErrorKind::OutOfMemory => "内存不足",
        io::ErrorKind::WriteZero => "写入失败（没有写进任何数据）",
        _ => "读写失败",
    }
}
