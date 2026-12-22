// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 撤销 / 重做恢复出的“已就绪”按当前配置复核缓存键：声音、档位、换一版在历史之外变过时，
//! 旧音频不再对应现在该念出来的样子，置过时重新排队（键其实没变的会直接命中缓存，不计费）。

use aw_project::{ProjectError, RenderCandidate};

use crate::key::engine_language;
use crate::scheduler::Scheduler;

impl Scheduler {
    /// 渲染器启动时调用一次；运行中收到排队、聚焦、播放提示、试听时也调用（别的窗口可能刚撤销过）。
    /// 置过时的句子会刷新进度。
    pub(crate) fn recheck_restored(&mut self) -> Result<(), ProjectError> {
        if !self.project.has_ready_checks()? {
            return Ok(());
        }
        let mut changed = false;
        for c in self.project.restored_ready_checks()? {
            let key = self.current_key(&c);
            changed |= self
                .project
                .settle_ready_check(c.id, c.rev, key.as_deref())?;
        }
        if changed {
            self.progress.reload(&self.project.progress_by_chapter()?);
            self.progress_dirty = true;
        }
        Ok(())
    }

    /// 按当前声音、档位、朗读模式算出的缓存键；引擎没配置或语言不支持时算不出。
    fn current_key(&self, c: &RenderCandidate) -> Option<String> {
        let (voice, kind) = self.route(c);
        let engine = self.engines.engine(kind)?;
        let language = engine_language(c.lang.as_code())?;
        Some(self.prepare(c, voice, kind, language, engine.as_ref()).key)
    }
}
