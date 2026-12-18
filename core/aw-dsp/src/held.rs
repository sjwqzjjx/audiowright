// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 流里的计划和句子：可以是借用，也可以是 `Arc`（流要放进长期存在的对象里时用）。

use std::ops::Deref;
use std::sync::Arc;

pub(crate) enum Held<'a, T: ?Sized> {
    Borrowed(&'a T),
    Shared(Arc<T>),
}

impl<T: ?Sized> Deref for Held<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self {
            Self::Borrowed(r) => r,
            Self::Shared(a) => a,
        }
    }
}
