// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 把一句变成引擎请求和产物清单，并在提交前查找可用的缓存文件。

use std::collections::HashMap;

use aw_project::{
    CLOUD_PROFILE_VOLC, Emotion, ProjectError, ReadyInfo, RenderCandidate, RenderManifest,
    SegmentKind,
};

use crate::engine::{Synth, SynthRequest};
use crate::instruct::{DEFAULT_INTENSITY, emotion_instruct};
use crate::key::{
    EngineKind, KeyParts, artifact_key, key_version, render_key, segment_seed, voice_identity,
};
use crate::scheduler::Scheduler;

pub(crate) struct Prepared {
    pub manifest: RenderManifest,
    pub req: SynthRequest,
}

/// 预设音色和克隆用不同的模型，低内存机器一次只装得下一个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelFamily {
    Preset,
    Clone,
}

impl ModelFamily {
    pub fn of(voice: &str) -> Self {
        if voice.starts_with("clone:") {
            Self::Clone
        } else {
            Self::Preset
        }
    }
}

/// 为了少换模型，最多连续越过这么多句，再久就轮到最前面的那句。
const MAX_JUMP: u32 = 8;
/// 找同类句时往后看的句数。
const GROUP_PAGE: u32 = 32;

/// 本次会话里引擎实际回落到的低档模型（目标档位 → 实际模型）。只有引擎亲自回落过才算目标模型
/// 不可用；渲染器重启、或目标模型合成成功后重新确认。
#[derive(Default)]
pub(crate) struct Fallbacks(HashMap<String, String>);

impl Fallbacks {
    pub fn note(&mut self, m: &RenderManifest) {
        if m.degraded() {
            self.0.insert(m.model_profile.clone(), m.model_id.clone());
        } else {
            self.0.remove(&m.model_profile);
        }
    }
}

impl Scheduler {
    /// 本机要念的句子用哪类模型；停顿、空白句和云端句没有。
    fn family(&self, c: &RenderCandidate) -> Option<ModelFamily> {
        if c.kind == SegmentKind::Pause || c.text_spoken.trim().is_empty() {
            return None;
        }
        let (voice, kind) = self.route(c);
        (kind == EngineKind::Local).then(|| ModelFamily::of(&voice))
    }

    /// 普通窗口里的下一句。预设和克隆混用时，优先取与上一句本机请求同类的，免得每句都换一次模型。
    /// 只有轮到换模型时才多读一页（`more` 表示窗口之后还有句子）。
    pub(crate) fn grouped(
        &mut self,
        ch: i64,
        list: Vec<RenderCandidate>,
        more: bool,
    ) -> Result<Option<RenderCandidate>, ProjectError> {
        let Some(first) = list.iter().find(|c| self.renderable(c)) else {
            return Ok(None);
        };
        // 云端句、停顿句不换模型，也不算轮到了前面的本机句，不能把越过的次数清零
        let Some(family) = self.family(first) else {
            return Ok(Some(first.clone()));
        };
        let last = self.last_family;
        let switching = last.is_some_and(|last| last != family);
        if !switching || self.jumped >= MAX_JUMP {
            self.jumped = 0;
            return Ok(Some(first.clone()));
        }
        let same = |c: &&RenderCandidate| self.family(c) == last && self.renderable(c);
        let mut found = list.iter().find(same).cloned();
        if found.is_none() && more {
            let page = self.project.unready_in_chapter(ch, GROUP_PAGE)?;
            found = page.iter().find(same).cloned();
        }
        let first = first.clone();
        self.jumped = if found.is_some() { self.jumped + 1 } else { 0 };
        Ok(Some(found.unwrap_or(first)))
    }

    /// 这句现成可用的成品。云端 v3 缓存可能没有清单，沿用原有的查找方式，避免再次付费。
    pub(crate) fn cached(
        &self,
        m: &RenderManifest,
        kind: EngineKind,
    ) -> Result<Option<ReadyInfo>, ProjectError> {
        let info = |key: String, model_id, duration_ms| ReadyInfo {
            render_key: Some(key),
            model_id,
            model_profile: Some(m.model_profile.clone()),
            duration_ms,
        };
        let key = &m.render_key;
        if kind == EngineKind::Volc {
            return Ok(match self.cache.probe(key) {
                Some(ms) => Some(info(key.clone(), self.project.model_for_key(key)?, ms)),
                None => None,
            });
        }
        let fallback = self.fallbacks.0.get(&m.model_profile);
        for model in std::iter::once(&m.model_profile).chain(fallback) {
            let artifact = artifact_key(key.clone(), &m.model_profile, model);
            if let Some(ms) = self.cache.probe(&artifact)
                && self
                    .project
                    .has_manifest(&artifact, &m.model_profile, model)?
            {
                return Ok(Some(info(artifact, Some(model.clone()), ms)));
            }
        }
        Ok(None)
    }

    pub(crate) fn prepare(
        &self,
        c: &RenderCandidate,
        voice: String,
        kind: EngineKind,
        language: &str,
        engine: &dyn Synth,
    ) -> Option<Prepared> {
        let (voice_revision, fingerprint) = voice_identity(&voice)?;
        let reference_fingerprint = fingerprint.map(str::to_owned);
        let seed = segment_seed(self.book_seed, &c.text_spoken, c.nonce);
        // Base 克隆只接受参考音与复核稿，不发送 CustomVoice 的情绪指令。
        let emotional = reference_fingerprint.is_none() && engine.supports_emotion(&voice);
        let req = self.request(c, voice, language, seed, emotional);
        let style = engine.style_key(&req);
        let profile = match kind {
            EngineKind::Local if reference_fingerprint.is_some() => {
                self.clone_model_profile.clone()
            }
            EngineKind::Local => self.model_profile.clone(),
            EngineKind::Volc => CLOUD_PROFILE_VOLC.to_string(),
        };
        let key = render_key(&KeyParts {
            text_spoken: &c.text_spoken,
            voice_id: &req.voice_id,
            voice_version: voice_revision,
            language: c.lang.as_code(),
            seed,
            model_profile: &profile,
            style: style.as_deref(),
            engine: kind,
        });
        let manifest = RenderManifest {
            render_key: key,
            key_version: key_version(kind),
            voice_id: req.voice_id.clone(),
            voice_revision,
            reference_fingerprint,
            model_profile: profile,
            model_id: String::new(),
            engine: kind.as_str().to_owned(),
            language: req.language.clone(),
            seed,
            style,
        };
        Some(Prepared { manifest, req })
    }

    /// 情绪只给角色台词：旁白（旁白角色或标题）固定平静，不带指令；单人模式、
    /// 声音不支持情绪时一律不带情绪。
    fn request(
        &self,
        c: &RenderCandidate,
        voice: String,
        language: &str,
        seed: u64,
        emotional: bool,
    ) -> SynthRequest {
        let speaks = emotional && !self.single && !c.is_narrator && c.kind != SegmentKind::Heading;
        let emotion = c.emotion.filter(|e| speaks && *e != Emotion::Neutral);
        let intensity = c.intensity.unwrap_or(DEFAULT_INTENSITY);
        let instruct = emotion
            .and_then(|e| emotion_instruct(e, intensity, c.lang))
            .map(str::to_string);
        SynthRequest {
            text: c.text_spoken.clone(),
            voice_id: voice,
            language: language.to_string(),
            seed,
            instruct,
            emotion,
            intensity,
        }
    }
}
