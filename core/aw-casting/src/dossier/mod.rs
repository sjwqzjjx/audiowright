// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 全书角色档案：选角前先认识全书人物，单章和全书选角共用。
//! `scan` 本机找人名 → `build` 请 AI 整理并校验 → `cast` 得到每章的角色表；
//! `sync` 与工程角色核对，`edit` 是用户的查看和修改。

mod acting;
mod ask;
pub(crate) mod build;
pub(crate) mod cast;
pub(crate) mod edit;
mod scan;
pub(crate) mod sync;
