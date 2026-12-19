// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 调度循环：取下一句 → 缓存命中直接就绪 → 否则提交引擎；同时在飞 ≤ 并发数。
//! 循环独占项目的写连接，跑在渲染线程的 current_thread 运行时上。

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use aw_project::{Project, ProjectError, ReadyInfo, RenderCandidate, SegmentKind, SegmentStatus};
use futures::future::{AbortHandle, Abortable, Aborted, BoxFuture};
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::mpsc;

use crate::cache::AudioCache;
use crate::engine::{Synth, SynthAudio, SynthError, SynthRequest};
use crate::events::{RenderEvent, RenderListener};
use crate::key::{
    KeyParts, VOICE_VERSION, VoiceSources, engine_for_voice, engine_language, render_key,
    resolve_segment_voice, segment_seed,
};
use crate::lock::RenderLock;
use crate::progress::ProgressTracker;
use crate::renderer::{Command, RendererConfig};

/// 一个在飞请求。`ticket` 区分同一句先后两次提交，旧的结果回来时直接丢弃；
/// `rev` 是提交时句子的内容版本，写回时不同（期间被改过）就丢弃结果。
pub(crate) struct Job {
    pub id: i64,
    pub chapter_id: i64,
    pub rev: i64,
    pub key: String,
    pub ticket: u64,
}

/// 播放提示：记下所在章和位置，句子被删除重建时按位置找回新句。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hint {
    pub segment_id: i64,
    pub chapter_id: i64,
    pub idx: u32,
}

/// 一次取句最多当场就绪这么多句（缓存命中、停顿句），之后先回到循环处理命令再继续。
/// 词典改动一次让几千句过时、大多直接命中缓存时，取消 / 暂停 / 阻塞调用不会被拖住。
pub(crate) const FILL_BUDGET: u32 = 64;

pub(crate) type Outcome = Result<Result<SynthAudio, SynthError>, Aborted>;

pub(crate) struct InFlight {
    pub chapter_id: i64,
    pub rev: i64,
    pub ticket: u64,
    pub abort: AbortHandle,
}

pub(crate) struct Scheduler {
    pub project: Project,
    /// 项目级渲染锁，停止时先释放再回复 shutdown 的等待方。
    pub lock: Option<RenderLock>,
    pub cache: AudioCache,
    pub engine: Arc<dyn Synth>,
    pub listener: Arc<dyn RenderListener>,
    pub concurrency: usize,
    pub lookahead: u32,
    pub voice_default: String,
    pub model_profile: String,
    pub book_seed: u64,
    pub book_voice: Option<String>,
    pub futures: FuturesUnordered<BoxFuture<'static, (Job, Outcome)>>,
    pub in_flight: HashMap<i64, InFlight>,
    pub next_ticket: u64,
    pub attempts: HashMap<i64, u32>,
    /// 换一版的句子 (segment_id, chapter_id)，最高优先级。
    pub regen: VecDeque<(i64, i64)>,
    /// 播放提示。
    pub hint: Option<Hint>,
    pub focus: Option<i64>,
    pub paused: bool,
    pub engine_down: bool,
    pub idle_sent: bool,
    pub progress: ProgressTracker,
    pub progress_dirty: bool,
    pub last_progress: Option<Instant>,
}

impl Scheduler {
    pub fn new(
        project: Project,
        lock: RenderLock,
        engine: Arc<dyn Synth>,
        listener: Arc<dyn RenderListener>,
        config: RendererConfig,
    ) -> Result<Self, ProjectError> {
        let mut progress = ProgressTracker::default();
        progress.reload(&project.progress_by_chapter()?);
        Ok(Self {
            lock: Some(lock),
            progress,
            cache: AudioCache::new(project.path()),
            book_seed: project.book_seed()?,
            book_voice: project.default_voice_id()?,
            project,
            engine,
            listener,
            concurrency: usize::try_from(config.concurrency.max(1)).unwrap_or(1),
            lookahead: config.lookahead,
            voice_default: config.voice_id_default,
            model_profile: config.model_profile,
            futures: FuturesUnordered::new(),
            in_flight: HashMap::new(),
            next_ticket: 0,
            attempts: HashMap::new(),
            regen: VecDeque::new(),
            hint: None,
            focus: None,
            paused: false,
            engine_down: false,
            idle_sent: false,
            progress_dirty: false,
            last_progress: None,
        })
    }

    pub fn emit(&self, event: RenderEvent) {
        self.listener.on_event(event);
    }

    pub async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Command>) {
        loop {
            let more = match self.fill() {
                Ok(more) => more,
                Err(e) => {
                    self.halt(&e);
                    false
                }
            };
            self.check_idle();
            let deadline = self.progress_deadline().map(tokio::time::Instant::from_std);
            // biased：先看命令和结果；取句还没做完（more）时不等待，处理完已到的消息就继续取
            tokio::select! {
                biased;
                cmd = rx.recv() => match cmd {
                    None => break self.stop(None),
                    Some(Command::Shutdown(reply)) => break self.stop(reply),
                    Some(cmd) => self.handle(cmd),
                },
                Some((job, outcome)) = self.futures.next(), if !self.futures.is_empty() => {
                    if let Err(e) = self.complete(job, outcome) {
                        self.halt(&e);
                    }
                }
                () = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)),
                    if deadline.is_some() => self.flush_progress(),
                () = std::future::ready(()), if more => {}
            }
        }
    }

    /// 数据库读写失败：暂停循环并告诉界面，等 `resume` 再试。
    pub fn halt(&mut self, e: &ProjectError) {
        if e.is_storage() {
            return self.storage_down(e);
        }
        self.paused = true;
        self.emit(RenderEvent::EngineUnavailable {
            message: format!("渲染暂停：{e}"),
        });
    }

    /// 存放位置不可用：暂停取句（和引擎不可用一样等 `resume`），只通知一次。
    pub fn storage_down(&mut self, e: &ProjectError) {
        if self.engine_down {
            return;
        }
        self.engine_down = true;
        self.emit(RenderEvent::StorageUnavailable {
            message: e.to_string(),
        });
    }

    fn can_take(&self) -> bool {
        !self.paused && !self.engine_down && self.in_flight.len() < self.concurrency
    }

    /// 在并发允许的范围内取句。缓存命中、停顿句当场就绪，不占并发，但计入 `FILL_BUDGET`；
    /// 预算用完返回 true（还有可能要取），让循环先处理命令。
    fn fill(&mut self) -> Result<bool, ProjectError> {
        let mut budget = FILL_BUDGET;
        while self.can_take() {
            if budget == 0 {
                return Ok(true);
            }
            let Some(c) = self.pick()? else { break };
            self.idle_sent = false;
            if !self.begin(c)? {
                budget -= 1;
            }
        }
        Ok(false)
    }

    fn renderable(&self, c: &RenderCandidate) -> bool {
        matches!(c.status, SegmentStatus::Pending | SegmentStatus::Stale)
            && !self.in_flight.contains_key(&c.id)
    }

    fn first_renderable(&self, list: Vec<RenderCandidate>) -> Option<RenderCandidate> {
        list.into_iter().find(|c| self.renderable(c))
    }

    /// 选下一句：换一版 → 播放提示之后 lookahead 句 → 当前章 → 队列里的章。
    fn pick(&mut self) -> Result<Option<RenderCandidate>, ProjectError> {
        while let Some((id, _)) = self.regen.pop_front() {
            // 换一版之后句子被删掉了：跳过
            if let Some(c) = self.project.find_candidate(id)?
                && self.renderable(&c)
            {
                return Ok(Some(c));
            }
        }
        if let Some(list) = self.hint_window()?
            && let Some(c) = self.first_renderable(list)
        {
            return Ok(Some(c));
        }
        let window = u32::try_from(self.concurrency + 1).unwrap_or(u32::MAX);
        if let Some(ch) = self.focus {
            let list = self.project.unready_in_chapter(ch, window)?;
            if let Some(c) = self.first_renderable(list) {
                return Ok(Some(c));
            }
        }
        for ch in self.project.queued_job_chapters()? {
            let list = self.project.unready_in_chapter(ch, window)?;
            let busy = self.in_flight.values().any(|f| f.chapter_id == ch);
            match self.first_renderable(list) {
                Some(c) => return Ok(Some(c)),
                None if !busy => self.finish_job(ch)?,
                None => {}
            }
        }
        Ok(None)
    }

    /// 播放提示之后的窗口。提示句被删除时改指同章同位置的新句，那里也没有句子了就清掉提示。
    fn hint_window(&mut self) -> Result<Option<Vec<RenderCandidate>>, ProjectError> {
        let Some(h) = self.hint else {
            return Ok(None);
        };
        if let Some(list) = self.project.lookahead_from(h.segment_id, self.lookahead)? {
            return Ok(Some(list));
        }
        self.hint = self
            .project
            .segment_id_at(h.chapter_id, h.idx)?
            .map(|segment_id| Hint { segment_id, ..h });
        match self.hint {
            Some(h) => self.project.lookahead_from(h.segment_id, self.lookahead),
            None => Ok(None),
        }
    }

    /// 处理选中的一句：停顿 / 空白 / 缓存命中当场就绪，否则提交引擎。提交了返回 true。
    fn begin(&mut self, c: RenderCandidate) -> Result<bool, ProjectError> {
        if c.kind == SegmentKind::Pause || c.text_spoken.trim().is_empty() {
            let info = ReadyInfo {
                render_key: None,
                model_id: None,
                model_profile: None,
                duration_ms: c.pause_ms.unwrap_or(0),
            };
            return self
                .ready(c.id, c.chapter_id, c.rev, &info, true)
                .map(|()| false);
        }
        let code = c.lang.as_code();
        let Some(language) = engine_language(code) else {
            let message = format!("不支持的语言：{code}");
            return self
                .give_up(c.id, c.chapter_id, c.rev, &message)
                .map(|()| false);
        };
        let voice = resolve_segment_voice(&VoiceSources {
            segment_override: c.voice_override.as_deref(),
            character: c.character_voice.as_deref(),
            is_narrator: c.is_narrator,
            book: self.book_voice.as_deref(),
            fallback: &self.voice_default,
        });
        let seed = segment_seed(self.book_seed, &c.text_spoken, c.nonce);
        let key = render_key(&KeyParts {
            text_spoken: &c.text_spoken,
            voice_id: &voice,
            voice_version: VOICE_VERSION,
            language: code,
            seed,
            model_profile: &self.model_profile,
            style: None,
            engine: engine_for_voice(&voice),
        });
        if let Some(ms) = self.cache.probe(&key) {
            let info = ReadyInfo {
                model_id: self.project.model_for_key(&key)?,
                model_profile: Some(self.model_profile.clone()),
                render_key: Some(key),
                duration_ms: ms,
            };
            return self
                .ready(c.id, c.chapter_id, c.rev, &info, true)
                .map(|()| false);
        }
        if !self.project.mark_rendering(c.id, c.rev)? {
            // 选中之后被另一条连接改过或删掉：下一轮重新选
            return Ok(false);
        }
        self.emit(RenderEvent::SegmentStarted {
            segment_id: c.id,
            chapter_id: c.chapter_id,
        });
        let req = SynthRequest {
            text: c.text_spoken,
            voice_id: voice,
            language: language.to_string(),
            seed,
        };
        let job = Job {
            id: c.id,
            chapter_id: c.chapter_id,
            rev: c.rev,
            key,
            ticket: 0,
        };
        self.submit(job, req);
        Ok(true)
    }

    fn submit(&mut self, job: Job, req: SynthRequest) {
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        let (abort, registration) = AbortHandle::new_pair();
        let engine = Arc::clone(&self.engine);
        let (id, chapter_id, rev) = (job.id, job.chapter_id, job.rev);
        let job = Job { ticket, ..job };
        let work = Abortable::new(async move { engine.synthesize(req).await }, registration);
        self.futures
            .push(Box::pin(async move { (job, work.await) }));
        self.in_flight.insert(
            id,
            InFlight {
                chapter_id,
                rev,
                ticket,
                abort,
            },
        );
    }

    /// 没事可做且没有在飞请求时发一次 Idle（进度事件先发完）。
    fn check_idle(&mut self) {
        let busy = self.paused || self.engine_down || !self.in_flight.is_empty();
        if busy || self.idle_sent || self.progress_dirty {
            return;
        }
        self.idle_sent = true;
        self.emit(RenderEvent::Idle);
    }
}
