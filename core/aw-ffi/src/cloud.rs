// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 云端 TTS（设计 §6）：火山引擎接到渲染器（按 `volc:` 前缀路由）、试听用的火山引擎、
//! 整书费用估算、每本书的花费与上限、单句换声音。金额单位一律是微元（百万分之一元）。
//!
//! 火山引擎部分**未经真实接口验证**（按公开文档实现，只做了回放测试）。

use std::sync::Arc;
use std::time::Duration;

use crate::engine::{EngineError, TtsAudio, TtsEngine, TtsRequest};
use crate::errors::ProjectError;
use crate::events::CoreEventListener;
use crate::llm::SecretStore;
use crate::project::Project;
use crate::renderer::{EngineAdapter, ListenerAdapter, Renderer, RendererConfig};

/// 火山引擎“豆包语音合成”的默认单价：5 元 / 万字符（= 5_000_000 微元）。
/// 取自火山引擎官方“豆包语音 · 模型价格”文档页里“语音合成大模型”的按量后付费价，
/// 2026-12-19 查阅；不同音色所属产品的价格可能不同，以控制台账单为准，用户可在设置里改。
pub const VOLC_DEFAULT_PRICE_MICRO_PER_10K: u64 = 5_000_000;

#[uniffi::export]
pub fn volc_default_price_micro_yuan_per_10k_chars() -> u64 {
    VOLC_DEFAULT_PRICE_MICRO_PER_10K
}

/// 微元 → “¥1.23”（分以下四舍五入）。
#[uniffi::export]
pub fn format_micro_yuan(micro_yuan: u64) -> String {
    aw_render::format_yuan(micro_yuan)
}

/// 火山引擎配置。凭据不在这里：每次请求时按名字从 `SecretStore`（钥匙串）取。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VolcTtsConfig {
    /// 完整接口地址（HTTP 非流式合成接口）。代码里不写死，由设置提供。
    pub endpoint: String,
    /// 业务集群，标准音色为 "volcano_tts"。
    #[uniffi(default = "volcano_tts")]
    pub cluster: String,
    /// 钥匙串里 appid 的名字。
    #[uniffi(default = "volc.appid")]
    pub app_id_secret_name: String,
    /// 钥匙串里 access token 的名字。
    #[uniffi(default = "volc.access_token")]
    pub token_secret_name: String,
    /// 同时在飞的请求数，0 取默认 4。
    #[uniffi(default = 4)]
    pub concurrency: u32,
    /// 单次请求超时，0 取默认 60 s。
    #[uniffi(default = 0)]
    pub timeout_ms: u32,
    /// 语速 0.2–3。
    #[uniffi(default = 1.0)]
    pub speed_ratio: f32,
}

/// 渲染器的云端选项。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CloudRenderOptions {
    /// nil：没配置火山引擎，用火山声音的句子直接失败并说明原因。
    pub volc: Option<VolcTtsConfig>,
    /// “只用本机”：云端声音的句子一律不合成（失败并说明原因）。
    pub local_only: bool,
    /// 单价（微元 / 万字符），0 表示不计费。
    pub price_micro_yuan_per_10k_chars: u64,
}

/// 整书还要花的云端费用（还没就绪、用云端声音的句子；不探测缓存，是上限估计）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CloudCostEstimate {
    pub segments: u32,
    pub chars: u64,
    pub cost_micro_yuan: u64,
}

/// 本书的云端花费。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CloudSpendInfo {
    pub spent_micro_yuan: u64,
    /// nil 表示不设上限。
    pub limit_micro_yuan: Option<u64>,
}

fn volc_core_config(c: &VolcTtsConfig) -> aw_cloud::VolcConfig {
    let mut cfg = aw_cloud::VolcConfig::new(c.endpoint.clone());
    if !c.cluster.trim().is_empty() {
        cfg.cluster = c.cluster.trim().to_string();
    }
    cfg.app_id_name = c.app_id_secret_name.clone();
    cfg.token_name = c.token_secret_name.clone();
    if c.concurrency > 0 {
        cfg.concurrency = usize::try_from(c.concurrency).unwrap_or(4);
    }
    if c.timeout_ms > 0 {
        cfg.timeout = Duration::from_millis(u64::from(c.timeout_ms));
    }
    cfg
}

struct Secrets(Arc<dyn SecretStore>);

impl aw_cloud::SecretStore for Secrets {
    fn get_secret(&self, name: &str) -> Option<String> {
        self.0.get_secret(name.to_string())
    }
}

/// 火山引擎 → 渲染器的 `Synth`。
pub(crate) struct VolcSynth {
    client: aw_cloud::VolcTts,
    speed_ratio: f32,
    /// 影响音色的固定参数（集群、语速），进缓存键：改了就不命中旧音频。
    settings_key: String,
}

impl VolcSynth {
    fn new(config: &VolcTtsConfig, secrets: Arc<dyn SecretStore>) -> Result<Self, String> {
        let core = volc_core_config(config);
        let speed_ratio = config.speed_ratio.clamp(0.2, 3.0);
        let settings_key = format!("cl={};sr={speed_ratio:.2}", core.cluster);
        let client =
            aw_cloud::VolcTts::new(core, Arc::new(Secrets(secrets))).map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            speed_ratio,
            settings_key,
        })
    }

    /// 发给火山的情绪参数：只有支持情绪的音色才传。
    fn emotion(&self, req: &aw_render::SynthRequest) -> Option<(&'static str, u8)> {
        if !aw_casting::volc_supports_emotion(&req.voice_id) {
            return None;
        }
        let emotion = aw_cloud::volc_emotion(req.emotion?.as_str())?;
        let tier = aw_project::intensity_tier(req.intensity);
        Some((emotion, aw_cloud::volc_emotion_scale(tier)))
    }

    async fn call(
        &self,
        req: &aw_render::SynthRequest,
    ) -> Result<aw_render::SynthAudio, aw_render::SynthError> {
        let Some(voice_type) = req.voice_id.strip_prefix(aw_render::VOLC_PREFIX) else {
            return Err(aw_render::SynthError::Failed(format!(
                "不是火山引擎的声音：{}",
                req.voice_id
            )));
        };
        let emotion = self.emotion(req);
        let r = aw_cloud::VolcRequest {
            text: req.text.clone(),
            voice_type: voice_type.to_string(),
            emotion: emotion.map(|(e, _)| e.to_string()),
            emotion_scale: emotion.map(|(_, s)| s),
            speed_ratio: self.speed_ratio,
        };
        match self.client.synthesize(r).await {
            Ok(a) => Ok(aw_render::SynthAudio {
                sample_rate: a.sample_rate,
                model_id: "volc-tts".into(),
                pcm_f32le: a.samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
            }),
            Err(aw_cloud::VolcError::Cancelled) => Err(aw_render::SynthError::Cancelled),
            // 客户端已对限流做完退避重试。暂停等用户继续，避免渲染器再按单句失败重试两轮。
            Err(e @ aw_cloud::VolcError::RateLimited) => {
                Err(aw_render::SynthError::Unavailable(e.to_string()))
            }
            Err(e) if e.is_unavailable() => Err(aw_render::SynthError::Unavailable(e.to_string())),
            Err(e) => Err(aw_render::SynthError::Failed(e.to_string())),
        }
    }
}

#[async_trait::async_trait]
impl aw_render::Synth for VolcSynth {
    async fn synthesize(
        &self,
        req: aw_render::SynthRequest,
    ) -> Result<aw_render::SynthAudio, aw_render::SynthError> {
        self.call(&req).await
    }

    /// 缓存键里的“风格”：集群、语速，加上实际发出的情绪参数（音色不支持情绪时不带）。
    fn style_key(&self, req: &aw_render::SynthRequest) -> Option<String> {
        let emotion = self
            .emotion(req)
            .map_or_else(String::new, |(e, s)| format!(";emo={e}:{s}"));
        Some(format!("volc:{}{emotion}", self.settings_key))
    }

    fn supports_emotion(&self, voice_id: &str) -> bool {
        aw_casting::volc_supports_emotion(voice_id)
    }
}

/// 试听用：把火山引擎包成 `TtsEngine`（不带情绪）。
struct VolcPreview(VolcSynth);

#[async_trait::async_trait]
impl TtsEngine for VolcPreview {
    async fn synthesize(&self, req: TtsRequest) -> Result<TtsAudio, EngineError> {
        let req = aw_render::SynthRequest {
            text: req.text,
            voice_id: req.voice_id,
            language: req.language,
            seed: req.seed,
            instruct: None,
            emotion: None,
            intensity: aw_render::DEFAULT_INTENSITY,
        };
        match self.0.call(&req).await {
            Ok(a) => Ok(TtsAudio {
                sample_rate: a.sample_rate,
                model_id: a.model_id,
                pcm_f32le: a.pcm_f32le,
            }),
            Err(aw_render::SynthError::Unavailable(message)) => {
                Err(EngineError::Unavailable { message })
            }
            Err(aw_render::SynthError::Failed(message)) => Err(EngineError::Failed { message }),
            Err(aw_render::SynthError::Cancelled) => Err(EngineError::Cancelled),
        }
    }
}

/// 火山引擎（试听声音用）。地址不合法时报 Failed。
/// 试听不计入本书花费、也不受花费上限约束（每次只合成一小段）；“只用本机”时界面不应提供火山试听。
#[uniffi::export]
pub fn volc_tts_engine(
    config: VolcTtsConfig,
    secrets: Arc<dyn SecretStore>,
) -> Result<Arc<dyn TtsEngine>, EngineError> {
    let synth =
        VolcSynth::new(&config, secrets).map_err(|message| EngineError::Failed { message })?;
    Ok(Arc::new(VolcPreview(synth)))
}

#[uniffi::export]
impl Renderer {
    /// 同 `start`，另带云端：`volc:` 前缀的声音交给火山引擎，本机与云端各自按自己的并发上限
    /// （本机 = `config.concurrency`，火山 = `cloud.volc.concurrency`）。
    /// 每成功合成一句云端句就记一次花费；超过本书上限时渲染暂停并推送
    /// `CoreEvent.CloudSpendLimitReached`，提高上限后 `resume()`。火山配置不合法时抛 Invalid。
    #[uniffi::constructor]
    pub fn start_with_cloud(
        project: Arc<Project>,
        engine: Arc<dyn TtsEngine>,
        listener: Arc<dyn CoreEventListener>,
        config: RendererConfig,
        cloud: CloudRenderOptions,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, ProjectError> {
        let path = project.path()?;
        let volc = match &cloud.volc {
            Some(c) => Some(Arc::new(
                VolcSynth::new(c, secrets).map_err(|message| ProjectError::Invalid { message })?,
            ) as Arc<dyn aw_render::Synth>),
            None => None,
        };
        let options = aw_render::CloudOptions {
            engine: volc,
            concurrency: cloud.volc.as_ref().map_or(0, |c| c.concurrency),
            local_only: cloud.local_only,
            price_micro_per_10k_chars: cloud.price_micro_yuan_per_10k_chars,
        };
        let inner = aw_render::Renderer::start_with_cloud(
            &path,
            Arc::new(EngineAdapter(engine)),
            options,
            Arc::new(ListenerAdapter(listener)),
            config.into(),
        )?;
        Ok(Arc::new(Self { inner }))
    }
}

#[uniffi::export]
impl Project {
    /// 单句换声音（nil 或空串清除）。声音变了时这一句置过时，返回 1，否则 0。停顿句报错。
    /// 渲染器启动后改的也会生效（渲染器每句都重新解析声音）。
    pub fn set_segment_voice_override(
        &self,
        segment_id: i64,
        voice_id: Option<String>,
    ) -> Result<u32, ProjectError> {
        Ok(self
            .lock()?
            .set_segment_voice_override(segment_id, voice_id.as_deref())?)
    }

    /// 整书还要花的云端费用。`voice_id_default` 同渲染器配置的默认声音。
    /// 只按声音解析，不看“只用本机”和火山是否已配置：这两种情况下云端句不会合成也不会花钱，
    /// 界面不要拿这个结果去弹费用确认。
    pub fn estimate_cloud_cost(
        &self,
        voice_id_default: String,
        price_micro_yuan_per_10k_chars: u64,
    ) -> Result<CloudCostEstimate, ProjectError> {
        let opts = aw_render::EstimateOptions {
            voice_id_default,
            price_micro_per_10k_chars: price_micro_yuan_per_10k_chars,
        };
        let e = aw_render::estimate_cloud_cost(&*self.lock()?, &opts)?;
        Ok(CloudCostEstimate {
            segments: e.segments,
            chars: e.chars,
            cost_micro_yuan: e.cost_micro,
        })
    }

    pub fn cloud_spend(&self) -> Result<CloudSpendInfo, ProjectError> {
        let s = self.lock()?.cloud_spend()?;
        Ok(CloudSpendInfo {
            spent_micro_yuan: s.spent_micro,
            limit_micro_yuan: s.limit_micro,
        })
    }

    /// 设置本书花费上限（nil 不设）。渲染器因上限暂停时，改完调它的 `resume()`。
    pub fn set_cloud_spend_limit(&self, limit_micro_yuan: Option<u64>) -> Result<(), ProjectError> {
        Ok(self.lock()?.set_cloud_spend_limit(limit_micro_yuan)?)
    }

    /// 已花费清零。
    pub fn reset_cloud_spent(&self) -> Result<(), ProjectError> {
        Ok(self.lock()?.reset_cloud_spent()?)
    }
}

#[cfg(test)]
#[path = "../../aw-cloud/tests/common/mod.rs"]
mod fake_http;
#[cfg(test)]
#[path = "../../aw-render/tests/common/mod.rs"]
mod render_test;

#[cfg(test)]
mod tests {
    use super::*;
    use aw_render::Synth;

    /// 走完整的调度器和火山客户端，仅在回环地址回放限流，核对实际 HTTP 请求数。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rate_limit_has_one_retry_budget() {
        use aw_render::{CloudOptions, RenderEvent};
        use fake_http::{FakeServer, Reply};

        let server = FakeServer::start(vec![Reply::json(429, "{}"); 12]).await;
        let mut cfg = aw_cloud::VolcConfig::new(&server.base_url);
        cfg.backoff_base = Duration::from_millis(1);
        let fake = aw_cloud::StaticSecrets::new([
            (cfg.app_id_name.as_str(), "test-only"),
            (cfg.token_name.as_str(), "test-only"),
        ]);
        let cloud = VolcSynth {
            client: aw_cloud::VolcTts::new(cfg, Arc::new(fake)).unwrap(),
            speed_ratio: 1.0,
            settings_key: String::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = render_test::make_project(dir.path(), 1, 1);
        let id = render_test::segments(&path, render_test::chapter_ids(&path)[0])[1].id;
        let p = aw_project::Project::open(&path).unwrap();
        p.set_segment_voice_override(id, Some("volc:BV001_streaming"))
            .unwrap();
        let rec = Arc::new(render_test::Recorder::default());
        let renderer = aw_render::Renderer::start_with_cloud(
            &path,
            Arc::new(render_test::FakeEngine::new(1)),
            CloudOptions {
                engine: Some(Arc::new(cloud)),
                price_micro_per_10k_chars: 10_000,
                ..Default::default()
            },
            rec.clone(),
            render_test::config(1),
        )
        .unwrap();
        renderer.enqueue_preview(vec![id]);
        rec.wait("限流重试结束", |events| {
            events.iter().any(|e| {
                matches!(
                    e,
                    RenderEvent::EngineUnavailable { .. }
                        | RenderEvent::SegmentFailed {
                            will_retry: false,
                            ..
                        }
                )
            })
        });
        renderer.shutdown().await;
        assert_eq!(server.requests().len(), 4);
        assert_eq!(
            rec.count(|e| matches!(e, RenderEvent::SegmentFailed { .. })),
            0
        );
        assert_eq!(
            p.segment(id).unwrap().status,
            aw_project::SegmentStatus::Pending
        );
        assert_eq!(p.cloud_spend().unwrap().spent_micro, 0);
    }

    struct NoSecrets;
    impl SecretStore for NoSecrets {
        fn get_secret(&self, _name: String) -> Option<String> {
            None
        }
    }

    fn synth(speed_ratio: f32, cluster: &str) -> VolcSynth {
        let config = VolcTtsConfig {
            endpoint: "http://127.0.0.1:9".into(),
            cluster: cluster.into(),
            app_id_secret_name: "volc.appid".into(),
            token_secret_name: "volc.access_token".into(),
            concurrency: 1,
            timeout_ms: 0,
            speed_ratio,
        };
        VolcSynth::new(&config, Arc::new(NoSecrets)).unwrap()
    }

    fn req(voice: &str, emotion: Option<aw_project::Emotion>) -> aw_render::SynthRequest {
        aw_render::SynthRequest {
            text: "你好".into(),
            voice_id: voice.into(),
            language: "chinese".into(),
            seed: 1,
            instruct: None,
            emotion,
            intensity: 0.5,
        }
    }

    /// 语速、集群改了，缓存键里的风格也要变，不能命中旧音频；情绪仍按音色是否支持区分。
    #[test]
    fn style_key_covers_speed_and_cluster() {
        let plain = req("volc:BV001_streaming", None);
        let base = synth(1.0, "volcano_tts").style_key(&plain);
        assert!(base.is_some());
        assert_ne!(base, synth(1.2, "volcano_tts").style_key(&plain));
        assert_ne!(base, synth(1.0, "other_cluster").style_key(&plain));
        assert_eq!(base, synth(1.0, " volcano_tts ").style_key(&plain));
        // 不支持情绪的音色：改情绪不改键；支持的音色：改情绪改键
        let angry = req("volc:BV001_streaming", Some(aw_project::Emotion::Angry));
        assert_eq!(base, synth(1.0, "volcano_tts").style_key(&angry));
        let s = synth(1.0, "volcano_tts");
        assert_ne!(
            s.style_key(&req("volc:BV700_streaming", None)),
            s.style_key(&req(
                "volc:BV700_streaming",
                Some(aw_project::Emotion::Angry)
            ))
        );
    }
}
