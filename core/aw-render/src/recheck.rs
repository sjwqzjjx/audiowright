// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 撤销 / 重做恢复出的“已就绪”按当前配置复核缓存键：声音、档位、换一版在历史之外变过时，
//! 旧音频不再对应现在该念出来的样子，置过时重新排队（键其实没变的会直接命中缓存，不计费）。

use aw_project::{ProjectError, RenderCandidate};

use crate::key::{KeyParts, LEGACY_KEY_VERSION, artifact_key, engine_language, versioned_key};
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
            let key = self.current_key(&c)?;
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

    /// 按当前文字、声音、朗读模式和成品**自己的**档位快照算出的缓存键；引擎没配置或语言不支持时算不出。
    /// 用户可能选了保留旧档位成品，所以这里不比较档位：该不该换档重做由调用方在启动前用
    /// `mark_stale_unless_profile` 决定。
    fn current_key(&self, c: &RenderCandidate) -> Result<Option<String>, ProjectError> {
        let old = self.project.render_manifest(c.id)?;
        // v13 及更早的项目没有清单，用句子上记录的档位按旧算法验证。新请求仍不能命中旧键。
        let (profile, version, actual) = match old {
            Some(m) => (m.model_profile, m.key_version, Some(m.model_id)),
            None => match self.project.recorded_profile(c.id)? {
                Some(profile) => (profile, LEGACY_KEY_VERSION, None),
                None => return Ok(None),
            },
        };
        let (voice, kind) = self.route(c);
        let (Some(engine), Some(language)) =
            (self.engines.engine(kind), engine_language(c.lang.as_code()))
        else {
            return Ok(None);
        };
        let Some(now) = self.prepare(c, voice, kind, language, engine.as_ref()) else {
            return Ok(None);
        };
        let m = now.manifest;
        let request = versioned_key(
            &KeyParts {
                text_spoken: &c.text_spoken,
                voice_id: &m.voice_id,
                voice_version: m.voice_revision,
                language: c.lang.as_code(),
                seed: m.seed,
                model_profile: &profile,
                style: m.style.as_deref(),
                engine: kind,
            },
            version,
        );
        Ok(Some(match actual {
            Some(actual) => artifact_key(request, &profile, &actual),
            None => request,
        }))
    }
}
