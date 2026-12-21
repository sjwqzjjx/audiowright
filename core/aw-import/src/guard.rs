// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导入入口的兜底：解析代码里任何意外的 panic 都转成中文的 `ImportError`，不把内部错误暴露给用户。

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ImportError;

/// panic 兜底时的提示（显示为“文件已损坏：…”）。
const PANIC_MESSAGE: &str = "读取时遇到无法处理的内容，无法导入";

/// 运行一段导入逻辑；里面 panic 时返回 `ImportError::Corrupt`。
/// 解析只读输入、产出新值，panic 后丢弃的中间状态不会被再用，所以 `AssertUnwindSafe` 是安全的。
/// 注意：栈溢出不是 panic，接不住，所以递归处都另设了深度上限。
pub fn guarded<T>(f: impl FnOnce() -> Result<T, ImportError>) -> Result<T, ImportError> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(ImportError::Corrupt(PANIC_MESSAGE.into())))
}
