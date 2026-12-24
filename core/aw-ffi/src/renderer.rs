// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染器：把项目里的句子交给 `TtsEngine` 合成，每句完成立即写缓存、更新状态并推送事件。
//! 所有控制方法同步返回（内部给渲染线程发消息），只有 `shutdown` 是 async。
//!
//! **线程**：`enqueue_*`、`regenerate`、`gc_cache` 会阻塞到渲染线程回复。渲染线程每当场
//! 就绪 64 句（缓存命中）就处理一次命令，通常几十毫秒；界面那条连接正在写库时最多再等
//! 5 s（SQLite busy_timeout）。请在后台线程（如 `Task.detached`）调用，不要在主线程上调。
//! 其余控制方法只发消息、立即返回。

use std::sync::Arc;

use crate::engine::{EngineError, TtsEngine, TtsRequest};
use crate::errors::ProjectError;
use crate::events::{CoreEvent, CoreEventListener};
use crate::project::Project;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RendererConfig {
    /// 同时在飞的请求数，取推理服务的通道数（默认 2）；0 视为 1。
    pub concurrency: u32,
    /// 句子、角色、书都没指定声音时用这个，例如 "qwen3:Vivian"。
    pub voice_id_default: String,
    /// 播放位置之后优先渲染的句数（建议 8）。
    pub lookahead: u32,
    /// 预设音色的目标模型，传 ModelID.rawValue@快照修订，兼容只有 ModelID.rawValue 的旧调用。
    /// 保留成品时直接启动。切换前按需调用 mark_stale_unless_profile 或 mark_degraded_stale。
    pub model_profile: String,
    /// 启动时就处于暂停（手动暂停、选角、回听占用、云端提示）：在第一次取句之前生效，
    /// 不会先派发请求或拉起合成进程。`resume()` / `resume_local()` 后才取句。
    #[uniffi(default = false)]
    pub start_paused: bool,
    /// 启动时云端就处于暂停（App 侧仍显示“云端已暂停”）：第一次取句之前生效，本机照常；
    /// 不推送 CloudPaused。`resume()` 解除。
    #[uniffi(default = false)]
    pub cloud_paused: bool,
    /// 克隆专用 Base 模型档位和快照。省略时只沿用预设音色的模型大小。
    #[uniffi(default = None)]
    pub clone_model_profile: Option<String>,
    /// 启动时就扣住的云端句，见 `hold_cloud`。
    #[uniffi(default = [])]
    pub held_cloud: Vec<i64>,
}

impl From<RendererConfig> for aw_render::RendererConfig {
    fn from(c: RendererConfig) -> Self {
        Self {
            concurrency: c.concurrency,
            voice_id_default: c.voice_id_default,
            lookahead: c.lookahead,
            model_profile: c.model_profile,
            stall: aw_render::StallPolicy::default(),
            start_paused: c.start_paused,
            cloud_paused: c.cloud_paused,
            clone_model_profile: c.clone_model_profile,
            held_cloud: c.held_cloud,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CacheGcStats {
    pub removed_files: u32,
    pub removed_bytes: u64,
    /// 导出正在进行（持有清理锁），本轮跳过；可能来自其他窗口或进程。
    pub skipped: bool,
}

/// 渲染器方法的错误。每个变体带中文 `message`。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum RendererError {
    #[error("{message}")]
    Project { message: String },
    #[error("{message}")]
    Io { message: String },
    #[error("{message}")]
    Stopped { message: String },
    /// 在事件回调里调用了阻塞方法。
    #[error("{message}")]
    Reentrant { message: String },
}

impl From<aw_render::RenderError> for RendererError {
    fn from(e: aw_render::RenderError) -> Self {
        use aw_render::RenderError as E;
        let message = e.to_string();
        match e {
            E::Project(_) => Self::Project { message },
            E::Io(_) => Self::Io { message },
            E::Stopped => Self::Stopped { message },
            E::Reentrant => Self::Reentrant { message },
        }
    }
}

/// 把外部引擎适配成渲染器的 `Synth`。音频字节直接移交，不复制。
pub(crate) struct EngineAdapter(pub(crate) Arc<dyn TtsEngine>);

#[async_trait::async_trait]
impl aw_render::Synth for EngineAdapter {
    async fn synthesize(
        &self,
        req: aw_render::SynthRequest,
    ) -> Result<aw_render::SynthAudio, aw_render::SynthError> {
        let req = TtsRequest {
            text: req.text,
            voice_id: req.voice_id,
            language: req.language,
            seed: req.seed,
            instruct: req.instruct,
        };
        match self.0.synthesize(req).await {
            Ok(a) => Ok(aw_render::SynthAudio {
                sample_rate: a.sample_rate,
                model_id: a.model_id,
                pcm_f32le: a.pcm_f32le,
            }),
            Err(e) => Err(synth_error(e)),
        }
    }
}

/// 本机引擎错误 → 渲染器错误。超时单独分出来，渲染器不再重试（推理服务已重试过一次）。
fn synth_error(e: EngineError) -> aw_render::SynthError {
    match e {
        EngineError::Unavailable { message } => aw_render::SynthError::Unavailable(message),
        EngineError::Failed { message } => aw_render::SynthError::Failed(message),
        EngineError::TimedOut { message } => aw_render::SynthError::TimedOut(message),
        EngineError::Cancelled => aw_render::SynthError::Cancelled,
    }
}

#[cfg(test)]
mod synth_error_tests {
    use super::*;

    #[test]
    fn local_timeout_maps_to_timed_out() {
        let e = synth_error(EngineError::TimedOut {
            message: "合成超时，工作进程已回收".into(),
        });
        assert_eq!(
            e,
            aw_render::SynthError::TimedOut("合成超时，工作进程已回收".into())
        );
        // 按类别而不是文案识别：Failed 里写着“合成超时”也照普通失败处理
        assert_eq!(
            synth_error(EngineError::Failed {
                message: "合成超时，工作进程已回收".into()
            }),
            aw_render::SynthError::Failed("合成超时，工作进程已回收".into())
        );
    }
}

pub(crate) struct ListenerAdapter(pub(crate) Arc<dyn CoreEventListener>);

impl aw_render::RenderListener for ListenerAdapter {
    fn on_event(&self, event: aw_render::RenderEvent) {
        use aw_render::RenderEvent as E;
        let event = match event {
            E::SegmentStarted {
                segment_id,
                chapter_id,
            } => CoreEvent::SegmentStarted {
                segment_id,
                chapter_id,
            },
            E::SegmentReady {
                segment_id,
                chapter_id,
                duration_ms,
                cached,
            } => CoreEvent::SegmentReady {
                segment_id,
                chapter_id,
                duration_ms,
                cached,
            },
            E::SegmentFailed {
                segment_id,
                chapter_id,
                message,
                will_retry,
            } => CoreEvent::SegmentRenderFailed {
                segment_id,
                chapter_id,
                message,
                will_retry,
            },
            E::ChapterReady { chapter_id } => CoreEvent::ChapterReady { chapter_id },
            E::Progress {
                queued_segments,
                ready_segments,
                failed_segments,
            } => CoreEvent::Progress {
                queued_segments,
                ready_segments,
                failed_segments,
            },
            E::EngineUnavailable { message } => CoreEvent::EngineUnavailable { message },
            E::CloudPaused {
                reason,
                detail,
                limited_requests,
            } => CoreEvent::CloudPaused {
                reason: reason.into(),
                detail,
                limited_requests,
            },
            E::StorageUnavailable { message, reopen } => {
                CoreEvent::StorageUnavailable { message, reopen }
            }
            E::CloudSpendLimitReached {
                spent_micro,
                limit_micro,
                message,
            } => CoreEvent::CloudSpendLimitReached {
                spent_micro_yuan: spent_micro,
                limit_micro_yuan: limit_micro,
                message,
            },
            E::CloudVoiceBlocked { segments, message } => {
                CoreEvent::CloudVoiceBlocked { segments, message }
            }
            E::RenderStalled { since_ms } => CoreEvent::RenderStalled { since_ms },
            E::Idle => CoreEvent::Idle,
        };
        self.0.on_event(event);
    }
}

/// 一个项目的渲染器。释放时停止（在飞请求取消、句子改回待合成）；排队的章留在项目里，
/// 下次 `start` 会接着做。
#[derive(uniffi::Object)]
pub struct Renderer {
    pub(crate) inner: aw_render::Renderer,
    pub(crate) volc: Option<Arc<crate::cloud::VolcSynth>>,
}

#[uniffi::export]
impl Renderer {
    /// 拿项目级渲染锁（项目包里的 render.lock）、打开项目自己的写连接，把上次遗留的
    /// “合成中”复位为待合成，在后台线程启动调度循环。`project` 只用来取路径，之后照常用它
    /// 查询和改文字。同一项目已有渲染器在运行时抛 `ProjectError.Busy`：换配置请先
    /// `await shutdown()` 再 `start`。
    ///
    /// 监听器在渲染线程上被持有到线程退出：监听器若强引用 Renderer 会形成循环，
    /// 请弱引用，或显式调用 `shutdown()` 停止。
    ///
    /// 书的默认声音只在启动时读一次：改了书默认声音之后要重启渲染器，否则过时的句子会按旧声音重做。
    /// （单句换声音、角色声音每句都重新解析，不用重启。）
    #[uniffi::constructor]
    pub fn start(
        project: Arc<Project>,
        engine: Arc<dyn TtsEngine>,
        listener: Arc<dyn CoreEventListener>,
        config: RendererConfig,
    ) -> Result<Arc<Self>, ProjectError> {
        let path = project.path()?;
        let inner = aw_render::Renderer::start(
            &path,
            Arc::new(EngineAdapter(engine)),
            Arc::new(ListenerAdapter(listener)),
            config.into(),
        )?;
        Ok(Arc::new(Self { inner, volc: None }))
    }

    /// 把一章加入队列，返回新入队的章数（已在排队时为 0）。阻塞到渲染线程确认，请在后台线程调用。
    pub fn enqueue_chapter(&self, chapter_id: i64) -> Result<u32, RendererError> {
        Ok(self.inner.enqueue_chapter(chapter_id)?)
    }

    /// 把一卷里朗读的章按章序加入队列。阻塞，请在后台线程调用。
    pub fn enqueue_volume(&self, volume_id: i64) -> Result<u32, RendererError> {
        Ok(self.inner.enqueue_volume(volume_id)?)
    }

    /// 把全书朗读的章按章序加入队列。阻塞，请在后台线程调用。
    pub fn enqueue_book(&self) -> Result<u32, RendererError> {
        Ok(self.inner.enqueue_book()?)
    }

    /// 播放位置：这一句起 `lookahead` 句最优先。
    pub fn hint_playback(&self, segment_id: i64) {
        self.inner.hint_playback(segment_id);
    }

    /// 当前打开的章（nil 表示没有）：已在排队时优先做；没排队的章不会因此开始合成。
    pub fn focus_chapter(&self, chapter_id: Option<i64>) {
        self.inner.focus_chapter(chapter_id);
    }

    /// 这一章的内容改过：以前排过队并做完的重新排队，没要求合成过的章不动。
    pub fn chapter_edited(&self, chapter_id: i64) {
        self.inner.chapter_edited(chapter_id);
    }

    /// 取消一章：任务置 Cancelled，在飞请求取消，结果丢弃。已经发出的云端请求直接放弃，
    /// 不留待核账记录，费用按已发出计入花费（取消全部、换一版、`shutdown` 同此）。
    pub fn cancel_chapter(&self, chapter_id: i64) {
        self.inner.cancel_chapter(chapter_id);
    }

    pub fn cancel_all(&self) {
        self.inner.cancel_all();
    }

    /// 不再取新句，在飞的做完。
    pub fn pause(&self) {
        self.inner.pause();
    }

    /// 只暂停云端句子：不再派发云端请求（在飞的做完），本机句照常渲染；不发 CloudPaused 事件
    /// （调用方自己发起，已知道状态）。内部重启渲染器后调用它可以保留“云端已暂停”。
    /// `resume()` 同时解除云端暂停。
    pub fn pause_cloud(&self) {
        self.inner.pause_cloud();
    }

    /// 扣住这些句子（例如切换声音的确认框打开时）：其中用云端声音的先不派发，在飞的照常做完；
    /// 本机句和其他云端句不受影响。每次整体替换，传空表示全部放开。不改变暂停状态，不发事件。
    pub fn hold_cloud(&self, segment_ids: Vec<i64>) {
        self.inner.hold_cloud(segment_ids);
    }

    /// 从暂停或 EngineUnavailable 中恢复（也解除云端暂停）。
    pub fn resume(&self) {
        self.inner.resume();
    }

    /// 只恢复本机取句（从暂停或 EngineUnavailable 中恢复），云端暂停保持。
    /// 选角、回听结束后的自动继续用它：一条命令完成，中间没有云端先被放开的空档。
    pub fn resume_local(&self) {
        self.inner.resume_local();
    }

    /// 换一版：nonce + 1，最高优先级重做。阻塞，请在后台线程调用。
    pub fn regenerate(&self, segment_id: i64) -> Result<(), RendererError> {
        Ok(self.inner.regenerate(segment_id)?)
    }

    /// 删掉不被任何句子引用的缓存文件（手动触发）。阻塞，请在后台线程调用。
    pub fn gc_cache(&self) -> Result<CacheGcStats, RendererError> {
        let s = self.inner.gc_cache()?;
        Ok(CacheGcStats {
            removed_files: s.removed_files,
            removed_bytes: s.removed_bytes,
            skipped: s.skipped,
        })
    }

    /// 取消在飞请求、把它们改回待合成，渲染循环退出后返回。
    pub async fn shutdown(&self) {
        self.inner.shutdown().await;
    }

    /// 内部重启（撤销、换声音、换档位、应用选角）用的停止：不再取新句，本机在飞的直接取消，
    /// 已发出的云端请求等它自然做完（照常写缓存、记花费），最多等 `timeout_ms` 毫秒；
    /// 到时还没回来的按已发出放弃、计入花费（同 `shutdown`）。返回放弃的云端请求数，
    /// 大于 0 时界面应提示“已按已发出计入 N 句”。返回后可以立即重新 `start`。
    pub async fn shutdown_settling_cloud(&self, timeout_ms: u64) -> u32 {
        self.inner
            .shutdown_settling_cloud(std::time::Duration::from_millis(timeout_ms))
            .await
    }
}
