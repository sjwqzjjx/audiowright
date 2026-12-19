// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 渲染器句柄：在独立线程上跑调度循环，方法只是给循环发消息。

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::thread::ThreadId;

use aw_project::{Project, ProjectError};
use tokio::sync::mpsc;

use crate::cache::GcStats;
use crate::engine::Synth;
use crate::events::{RenderEvent, RenderListener};
use crate::lock::RenderLock;
use crate::routing::{CloudOptions, Engines};
use crate::scheduler::Scheduler;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendererConfig {
    /// 同时在飞的请求数，取推理服务的通道数；0 视为 1。
    pub concurrency: u32,
    /// 句子、角色、书都没指定声音时用这个。
    pub voice_id_default: String,
    /// 播放位置之后优先渲染的句数。
    pub lookahead: u32,
    /// 首选模型档位（App 按推理设置算出的模型 id，如 "qwen3-tts-1.7b-customvoice-8bit"），进缓存键。
    /// 换档位时先 `Project::mark_stale_unless_profile`，再用新档位启动渲染器。
    pub model_profile: String,
    /// 卡住检测的参数（设计 §11-1），默认 6 倍中位数、下限 2 分钟、首句前 10 分钟。
    pub stall: crate::StallPolicy,
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            concurrency: 2,
            voice_id_default: String::new(),
            lookahead: 8,
            model_profile: String::new(),
            stall: crate::StallPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error("读写缓存失败：{0}")]
    Io(String),
    #[error("渲染器已停止")]
    Stopped,
    #[error("不能在渲染事件回调里调用这个方法")]
    Reentrant,
}

/// 排队目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Chapter(i64),
    Volume(i64),
    Book,
}

type Reply<T> = std_mpsc::SyncSender<Result<T, RenderError>>;

pub(crate) enum Command {
    Enqueue(Target, Reply<u32>),
    Hint(i64),
    Focus(Option<i64>),
    CancelChapter(i64),
    CancelAll,
    Pause,
    Resume,
    Regenerate(i64, Reply<()>),
    Preview(Vec<i64>),
    Gc(Reply<GcStats>),
    Shutdown(Option<futures::channel::oneshot::Sender<()>>),
}

/// 一个项目的渲染器。drop 时停止（在飞请求取消、句子改回待合成），不等待线程结束，
/// 锁在线程退出时才释放；要马上用新配置重启，请先 `shutdown().await`。
pub struct Renderer {
    tx: mpsc::UnboundedSender<Command>,
    thread: ThreadId,
}

impl Renderer {
    /// 拿项目级渲染锁、打开项目自己的写连接、把上次遗留的“合成中”复位，在新线程上启动调度循环。
    /// 同一项目已有渲染器在运行时返回 `ProjectError::Busy`（换配置请先 `shutdown` 旧的）。
    pub fn start(
        project_dir: &Path,
        engine: Arc<dyn Synth>,
        listener: Arc<dyn RenderListener>,
        config: RendererConfig,
    ) -> Result<Self, ProjectError> {
        Self::start_with_cloud(
            project_dir,
            engine,
            CloudOptions::default(),
            listener,
            config,
        )
    }

    /// 同 [`Renderer::start`]，另带云端引擎：`volc:` 前缀的声音交给 `cloud.engine`，
    /// 本机与云端各自按自己的并发上限（本机 = `config.concurrency`，云端 = `cloud.concurrency`）。
    pub fn start_with_cloud(
        project_dir: &Path,
        engine: Arc<dyn Synth>,
        cloud: CloudOptions,
        listener: Arc<dyn RenderListener>,
        config: RendererConfig,
    ) -> Result<Self, ProjectError> {
        let lock = RenderLock::acquire(project_dir)?;
        let project = Project::open(project_dir)?;
        project.reset_rendering()?;
        let engines = Engines::new(engine, config.concurrency, cloud);
        let scheduler = Scheduler::new(project, lock, engines, Arc::clone(&listener), config)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = std::thread::Builder::new()
            .name("aw-render".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                {
                    Ok(rt) => rt.block_on(scheduler.run(rx)),
                    Err(e) => listener.on_event(RenderEvent::EngineUnavailable {
                        message: format!("渲染器启动失败：{e}"),
                    }),
                }
            })
            .map_err(|e| ProjectError::Io(format!("渲染线程启动失败：{e}")))?;
        Ok(Self {
            tx,
            thread: handle.thread().id(),
        })
    }

    fn send(&self, cmd: Command) {
        // 循环已退出时消息无处可去，控制方法本来就不返回结果
        let _ = self.tx.send(cmd);
    }

    /// 发消息并阻塞等回复。渲染线程每当场就绪 `FILL_BUDGET`（64）句就回来处理一次命令，
    /// 通常几十毫秒内回复；另一条连接正持有写锁时最多再等 SQLite 的 busy_timeout（5 s）。
    /// **请在后台线程调用**，不要在主线程上调。在渲染线程上调用会死锁，直接拒绝。
    fn call<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Result<T, RenderError> {
        if std::thread::current().id() == self.thread {
            return Err(RenderError::Reentrant);
        }
        let (reply, rx) = std_mpsc::sync_channel(1);
        self.tx
            .send(make(reply))
            .map_err(|_| RenderError::Stopped)?;
        rx.recv().map_err(|_| RenderError::Stopped)?
    }

    /// 把一章加入队列，返回新入队的章数（已在排队时为 0）。
    pub fn enqueue_chapter(&self, chapter_id: i64) -> Result<u32, RenderError> {
        self.call(|r| Command::Enqueue(Target::Chapter(chapter_id), r))
    }

    /// 把一卷里朗读的章按章序加入队列。
    pub fn enqueue_volume(&self, volume_id: i64) -> Result<u32, RenderError> {
        self.call(|r| Command::Enqueue(Target::Volume(volume_id), r))
    }

    /// 把全书朗读的章按章序加入队列。
    pub fn enqueue_book(&self) -> Result<u32, RenderError> {
        self.call(|r| Command::Enqueue(Target::Book, r))
    }

    /// 播放位置：这一句起 `lookahead` 句最优先。
    pub fn hint_playback(&self, segment_id: i64) {
        self.send(Command::Hint(segment_id));
    }

    /// 当前打开的章（None 表示没有）。
    pub fn focus_chapter(&self, chapter_id: Option<i64>) {
        self.send(Command::Focus(chapter_id));
    }

    pub fn cancel_chapter(&self, chapter_id: i64) {
        self.send(Command::CancelChapter(chapter_id));
    }

    pub fn cancel_all(&self) {
        self.send(Command::CancelAll);
    }

    /// 不再取新句，在飞的做完。
    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    /// 从暂停或“引擎不可用”中恢复。
    pub fn resume(&self) {
        self.send(Command::Resume);
    }

    /// 试听计划：这些句子在“换一版”之后、播放提示之前优先合成（不排章、不改 nonce），
    /// 已就绪的直接跳过；结果进正常缓存。
    pub fn enqueue_preview(&self, segment_ids: Vec<i64>) {
        self.send(Command::Preview(segment_ids));
    }

    /// 换一版：nonce + 1，最高优先级重做。
    pub fn regenerate(&self, segment_id: i64) -> Result<(), RenderError> {
        self.call(|r| Command::Regenerate(segment_id, r))
    }

    /// 删掉不被任何句子引用的缓存文件。
    pub fn gc_cache(&self) -> Result<GcStats, RenderError> {
        self.call(Command::Gc)
    }

    /// 取消在飞请求、把它们改回待合成、释放项目锁后返回；之后可以立即重新 `start`。
    pub async fn shutdown(&self) {
        let (tx, rx) = futures::channel::oneshot::channel();
        if self.tx.send(Command::Shutdown(Some(tx))).is_ok() {
            // 循环提前退出时发送端被丢弃，同样视为已停止
            let _ = rx.await;
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.send(Command::Shutdown(None));
    }
}
