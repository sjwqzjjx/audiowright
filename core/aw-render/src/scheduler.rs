// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 调度循环：取下一句 → 缓存命中直接就绪 → 否则提交引擎；同时在飞 ≤ 并发数。
//! 循环独占项目的写连接，跑在渲染线程的 current_thread 运行时上。

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use aw_project::{
    CLOUD_PROFILE_VOLC, CloudSpend, Emotion, NarrationMode, Project, ProjectError, ReadyInfo,
    RenderCandidate, SegmentKind, SegmentStatus,
};
use futures::future::{AbortHandle, Abortable, Aborted, BoxFuture};
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::mpsc;

use crate::cache::AudioCache;
use crate::engine::{Synth, SynthAudio, SynthError, SynthRequest};
use crate::events::{RenderEvent, RenderListener};
use crate::instruct::{DEFAULT_INTENSITY, emotion_instruct};
use crate::key::{
    EngineKind, KeyParts, VOICE_VERSION, VoiceSources, engine_for_voice, engine_language,
    render_key, resolve_segment_voice, segment_seed,
};
use crate::lock::RenderLock;
use crate::progress::ProgressTracker;
use crate::renderer::{Command, RendererConfig};
use crate::routing::{Engines, billable_chars, cloud_cost_micro};
use crate::stall::StallWatch;

/// 试听和换一版是一次性取出的，失败时需要按原优先级放回。常规句由播放提示或章队列重新选取。
#[derive(Clone, Copy)]
pub(crate) enum Source {
    Regular,
    Preview,
    Regenerate,
}

/// 同一份音频的每个使用者独立校验版本、取消和重试。
pub(crate) struct Job {
    pub id: i64,
    pub chapter_id: i64,
    pub rev: i64,
    pub source: Source,
}

/// 最后一个使用者取消后可能立即重新提交同一个键，用票号排除旧结果。
pub(crate) struct RequestId {
    pub key: String,
    pub ticket: u64,
}

pub(crate) struct Prepared {
    pub key: String,
    profile: String,
    req: SynthRequest,
}

/// 播放提示：记下所在章和位置，句子被删除重建时按位置找回新句。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hint {
    pub segment_id: i64,
    pub chapter_id: i64,
    pub idx: u32,
}

/// 一次取句最多处理这么多不占新通道的句子（缓存命中、停顿、合并），之后先处理命令。
/// 词典改动一次让几千句过时、大多直接命中缓存时，取消 / 暂停 / 阻塞调用不会被拖住。
pub(crate) const FILL_BUDGET: u32 = 64;

pub(crate) type Outcome = Result<Result<SynthAudio, SynthError>, Aborted>;

pub(crate) struct InFlight {
    pub jobs: Vec<Job>,
    pub profile: String,
    pub ticket: u64,
    pub abort: AbortHandle,
    /// 取消和 HTTP 提交竞争同一个标志。先取消就不发，先提交再取消要记未决。
    pub dispatch: Option<(String, Arc<AtomicBool>)>,
    pub engine: EngineKind,
    pub cost: u64,
    /// 提交给引擎的时刻（卡住检测记耗时用）。
    pub started: Instant,
}

pub(crate) struct Scheduler {
    pub project: Project,
    /// 项目级渲染锁，停止时先释放再回复 shutdown 的等待方。
    pub lock: Option<RenderLock>,
    pub cache: AudioCache,
    pub engines: Engines,
    pub listener: Arc<dyn RenderListener>,
    pub lookahead: u32,
    pub voice_default: String,
    pub model_profile: String,
    pub book_seed: u64,
    pub book_voice: Option<String>,
    /// 书的朗读模式（启动时读一次）：单人模式不用角色声音、不带情绪。
    pub single: bool,
    pub futures: FuturesUnordered<BoxFuture<'static, (RequestId, Outcome)>>,
    /// 每个缓存键只占一个通道、预留一份费用。
    pub in_flight: HashMap<String, InFlight>,
    pub next_ticket: u64,
    /// 句子 ID → (内容版本, 已失败次数)，编辑后的新版本不继承旧错误。
    pub attempts: HashMap<i64, (i64, u32)>,
    /// 换一版的句子 (segment_id, chapter_id)，最高优先级。
    pub regen: VecDeque<(i64, i64)>,
    /// 试听计划的句子，次于换一版。
    pub preview: VecDeque<i64>,
    /// 播放提示。
    pub hint: Option<Hint>,
    pub focus: Option<i64>,
    /// 云端不可用时上次找到本机句的页（章、起点句）。只记位置，取句时重读内容和状态。
    local_page: Option<(i64, i64)>,
    pub paused: bool,
    pub engine_down: bool,
    pub idle_sent: bool,
    pub progress: ProgressTracker,
    pub progress_dirty: bool,
    pub last_progress: Option<Instant>,
    /// 本书云端花费（启动和 resume 时从库里读，成功一句累加一次）。
    pub spend: CloudSpend,
    /// 在飞云端请求预留的费用。
    pub reserved_micro: u64,
    pub cloud: crate::spend::CloudLedger,
    /// 因花费上限暂停，已通知过。
    pub spend_halted: bool,
    /// 因云端声音被设置拦下而暂停，已通知过。
    pub cloud_block_halted: bool,
    /// 上一轮取句因引擎满落空：引擎腾出空位（有句子做完）或来了命令之前不再扫描。
    pub starved: bool,
    /// 卡住检测。
    pub stall: StallWatch,
    /// 正在为内部重启收尾：等已发出的云端请求做完（见 control.rs 的 `begin_settle`）。
    pub settling: Option<crate::control::Settling>,
}

impl Scheduler {
    pub fn new(
        project: Project,
        lock: RenderLock,
        engines: Engines,
        listener: Arc<dyn RenderListener>,
        config: RendererConfig,
    ) -> Result<Self, ProjectError> {
        project.recover_cloud_requests()?;
        let mut engines = engines;
        // 调用方带来的云端暂停在第一次取句之前生效，不留派发云端请求的空档
        if config.cloud_paused {
            engines.throttle.pause();
        }
        let mut progress = ProgressTracker::default();
        progress.reload(&project.progress_by_chapter()?);
        Ok(Self {
            lock: Some(lock),
            progress,
            cache: AudioCache::new(project.path()),
            book_seed: project.book_seed()?,
            book_voice: project.default_voice_id()?,
            single: project.narration_mode()? == NarrationMode::Single,
            spend: project.cloud_spend()?,
            project,
            engines,
            listener,
            lookahead: config.lookahead,
            voice_default: config.voice_id_default,
            model_profile: config.model_profile,
            futures: FuturesUnordered::new(),
            in_flight: HashMap::new(),
            next_ticket: 0,
            attempts: HashMap::new(),
            regen: VecDeque::new(),
            preview: VecDeque::new(),
            hint: None,
            focus: None,
            local_page: None,
            paused: config.start_paused,
            engine_down: false,
            idle_sent: false,
            progress_dirty: false,
            last_progress: None,
            reserved_micro: 0,
            cloud: Default::default(),
            spend_halted: false,
            cloud_block_halted: false,
            starved: false,
            stall: StallWatch::new(config.stall),
            settling: None,
        })
    }

    pub fn emit(&self, event: RenderEvent) {
        self.listener.on_event(event);
    }

    pub async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Command>) {
        if let Err(e) = self.recheck_restored() {
            self.halt(&e);
        }
        loop {
            if self.finish_settle(Instant::now()) {
                break;
            }
            // 即使其他就绪事件抢先被选中，到期后也一定重新取句。
            if self.engines.throttle.take_expired(Instant::now()) {
                self.starved = false;
            }
            let more = match self.fill() {
                Ok(more) => more,
                Err(e) => {
                    self.halt(&e);
                    false
                }
            };
            self.check_idle();
            let deadline = self.progress_deadline().map(tokio::time::Instant::from_std);
            let stall_at = self
                .stall
                .deadline(!self.in_flight.is_empty())
                .map(tokio::time::Instant::from_std);
            let throttle_at = self
                .engines
                .throttle
                .deadline()
                .map(tokio::time::Instant::from_std);
            let settle_at = self
                .settling
                .as_ref()
                .map(|s| tokio::time::Instant::from_std(s.deadline));
            // biased：先看命令和结果；取句还没做完（more）时不等待，处理完已到的消息就继续取
            tokio::select! {
                biased;
                cmd = rx.recv() => match cmd {
                    None => break self.stop(None),
                    Some(Command::Shutdown(reply)) => break self.stop(reply),
                    Some(Command::Settle(timeout, reply)) => self.begin_settle(timeout, reply),
                    Some(cmd) => self.handle(cmd),
                },
                Some((request, outcome)) = self.futures.next(), if !self.futures.is_empty() => {
                    if let Err(e) = self.complete(request, outcome) {
                        self.halt(&e);
                    }
                }
                () = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)),
                    if deadline.is_some() => self.flush_progress(),
                () = tokio::time::sleep_until(stall_at.unwrap_or_else(tokio::time::Instant::now)),
                    if stall_at.is_some() => self.check_stall(),
                // 云端退避到点：云端通道重新可用，重新扫描
                () = tokio::time::sleep_until(throttle_at.unwrap_or_else(tokio::time::Instant::now)),
                    if throttle_at.is_some() => {},
                // 收尾等云端到点：回到循环开头放弃剩下的
                () = tokio::time::sleep_until(settle_at.unwrap_or_else(tokio::time::Instant::now)),
                    if settle_at.is_some() => {},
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

    fn busy(&self, kind: EngineKind) -> usize {
        self.in_flight.values().filter(|f| f.engine == kind).count()
    }

    fn has_room(&self, kind: EngineKind) -> bool {
        self.busy(kind) < self.engines.limit(kind)
    }

    /// 通道全满时仍检查一次性任务的队首，它们可能无需新通道。
    fn can_take(&self) -> bool {
        !self.paused
            && !self.engine_down
            && !self.starved
            && (!self.regen.is_empty() || !self.preview.is_empty() || self.has_free_lane())
    }

    fn has_free_lane(&self) -> bool {
        self.has_room(EngineKind::Local) || self.has_room(EngineKind::Volc)
    }

    /// 有引擎满了（取句落空可能只是因为它满了）。
    fn some_engine_full(&self) -> bool {
        !self.has_room(EngineKind::Local)
            || (self.engines.cloud_usable() && !self.has_room(EngineKind::Volc))
    }

    /// 这一句用的声音与引擎。单人模式按旁白解析（单句换声音 → 书默认 → 渲染器默认）。
    pub(crate) fn route(&self, c: &RenderCandidate) -> (String, EngineKind) {
        let voice = resolve_segment_voice(&VoiceSources {
            segment_override: c.voice_override.as_deref(),
            character: if self.single {
                None
            } else {
                c.character_voice.as_deref()
            },
            is_narrator: self.single || c.is_narrator,
            book: self.book_voice.as_deref(),
            fallback: &self.voice_default,
        });
        let kind = engine_for_voice(&voice);
        (voice, kind)
    }

    /// 在并发允许的范围内取句。缓存命中、停顿句当场就绪，不占并发，但计入 `FILL_BUDGET`；
    /// 预算用完返回 true（还有可能要取），让循环先处理命令。
    fn fill(&mut self) -> Result<bool, ProjectError> {
        let mut budget = FILL_BUDGET;
        while self.can_take() {
            if budget == 0 {
                return Ok(true);
            }
            let Some((c, source)) = self.pick()? else {
                // 只是引擎满了才落空：等句子做完或来命令再扫，免得每个事件都把排队章扫一遍
                self.starved = self.some_engine_full();
                break;
            };
            self.idle_sent = false;
            if !self.begin(c, source)? {
                budget -= 1;
            }
        }
        Ok(false)
    }

    fn active_jobs(&self) -> impl Iterator<Item = &Job> {
        self.in_flight.values().flat_map(|flight| &flight.jobs)
    }

    /// 待合成且不在飞。
    fn unready(&self, c: &RenderCandidate) -> bool {
        matches!(c.status, SegmentStatus::Pending | SegmentStatus::Stale)
            && !self.active_jobs().any(|job| job.id == c.id)
    }

    /// 待合成、不在飞、所属引擎有空位（停顿句、空白句不占引擎）。
    /// 云端声音被设置拦下的句子也算：交给 `begin` 去暂停并说明原因。
    fn renderable(&self, c: &RenderCandidate) -> bool {
        self.unready(c)
            && (c.kind == SegmentKind::Pause || c.text_spoken.trim().is_empty() || {
                let kind = self.route(c).1;
                self.engines.blocked(kind) || self.has_room(kind)
            })
    }

    fn first_renderable(&self, list: Vec<RenderCandidate>) -> Option<RenderCandidate> {
        list.into_iter().find(|c| self.renderable(c))
    }

    /// 单通道也能把同键试听合并进正在执行的请求，取消其中一句不会中断另一句。
    fn can_join(&self, c: &RenderCandidate) -> bool {
        if !self.unready(c) {
            return false;
        }
        let (voice, kind) = self.route(c);
        let Some(engine) = self.engines.engine(kind) else {
            return false;
        };
        let Some(language) = engine_language(c.lang.as_code()) else {
            return false;
        };
        let prepared = self.prepare(c, voice, kind, language, engine.as_ref());
        self.in_flight.contains_key(&prepared.key)
    }

    /// 选下一句：换一版 → 试听计划 → 播放提示之后 lookahead 句 → 当前章 → 队列里的章。
    fn pick(&mut self) -> Result<Option<(RenderCandidate, Source)>, ProjectError> {
        let full = !self.has_free_lane();
        // 换一版：能做的取出；已删除、已不待合成的丢掉；只是引擎满了的留在队列里
        let mut i = 0;
        while let Some(&(id, _)) = self.regen.get(i) {
            match self.project.find_candidate(id)? {
                Some(c) if self.renderable(&c) || self.can_join(&c) => {
                    self.regen.remove(i);
                    return Ok(Some((c, Source::Regenerate)));
                }
                Some(c) if full && self.unready(&c) => break,
                Some(c) if self.unready(&c) => i += 1,
                _ => {
                    self.regen.remove(i);
                }
            }
        }
        let mut i = 0;
        while let Some(&id) = self.preview.get(i) {
            match self.project.find_candidate(id)? {
                Some(c) if self.renderable(&c) || self.can_join(&c) => {
                    self.preview.remove(i);
                    return Ok(Some((c, Source::Preview)));
                }
                Some(c) if full && self.unready(&c) => break,
                Some(c) if self.unready(&c) => i += 1,
                _ => {
                    self.preview.remove(i);
                }
            }
        }
        // 通道全满时避免逐章扫描，普通队列等请求完成后直接命中缓存。
        if full {
            return Ok(None);
        }
        if let Some(list) = self.hint_window()?
            && let Some(c) = self.first_renderable(list)
        {
            return Ok(Some((c, Source::Regular)));
        }
        let window = self.engines.window();
        if let Some(ch) = self.focus {
            let list = self.project.unready_in_chapter(ch, window)?;
            if let Some(c) = self.chapter_candidate(ch, list, window)? {
                return Ok(Some((c, Source::Regular)));
            }
        }
        for ch in self.project.queued_job_chapters()? {
            let list = self.project.unready_in_chapter(ch, window)?;
            // 还有待合成的句子只是引擎满了：不算做完
            let busy = self.active_jobs().any(|job| job.chapter_id == ch)
                || list.iter().any(|c| self.unready(c));
            match self.chapter_candidate(ch, list, window)? {
                Some(c) => return Ok(Some((c, Source::Regular))),
                None if !busy => self.finish_job(ch)?,
                None => {}
            }
        }
        Ok(None)
    }

    /// 普通窗口被退避或暂停的云端句占满时，分页向后找本机句，避免每取一句都读入整章。
    fn chapter_candidate(
        &mut self,
        ch: i64,
        list: Vec<RenderCandidate>,
        window: u32,
    ) -> Result<Option<RenderCandidate>, ProjectError> {
        let Some(last) = list.last() else {
            return Ok(None);
        };
        let mut cursor = last.id;
        let full = list.len() == window as usize;
        let first = self.first_renderable(list);
        if first.is_some() || !full || !self.engines.cloud_usable() {
            return Ok(first);
        }

        const PAGE: u32 = 128;
        let mut hint = self.local_page.filter(|&(chapter, _)| chapter == ch);
        while self.engines.limit(EngineKind::Volc) == 0 {
            // 优先重读上次命中的页。该页已做完或起点被删时，从普通窗口末尾重新查找。
            let start = hint.take().map_or(cursor, |(_, id)| id);
            let page = self
                .project
                .lookahead_from(start, PAGE)?
                .unwrap_or_default();
            let next = page
                .last()
                .filter(|c| c.chapter_id == ch && page.len() == PAGE as usize)
                .map(|c| c.id);
            if let Some(c) = page
                .into_iter()
                .take_while(|c| c.chapter_id == ch)
                .find(|c| self.renderable(c))
            {
                self.local_page = Some((ch, start));
                return Ok(Some(c));
            }
            if start == cursor {
                let Some(next) = next else { break };
                cursor = next;
            } else {
                self.local_page = None;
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

    pub fn restore_source(&mut self, job: &Job) {
        match job.source {
            Source::Regular => {}
            Source::Preview => self.preview.push_front(job.id),
            Source::Regenerate => self.regen.push_front((job.id, job.chapter_id)),
        }
    }

    /// 只有真正发起新的引擎请求才返回 true。
    fn begin(&mut self, c: RenderCandidate, source: Source) -> Result<bool, ProjectError> {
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
        let (voice, kind) = self.route(&c);
        let job = Job {
            id: c.id,
            chapter_id: c.chapter_id,
            rev: c.rev,
            source,
        };
        let engine = match self.engines.engine(kind) {
            Some(e) if !self.engines.blocked(kind) => Arc::clone(e),
            _ => {
                self.restore_source(&job);
                return self.cloud_voice_blocked().map(|()| false);
            }
        };
        let prepared = self.prepare(&c, voice, kind, language, engine.as_ref());
        // 合并必须早于费用检查，即使剩余预算为零也可以共享已经预留的请求。
        if let Some(flight) = self.in_flight.get_mut(&prepared.key) {
            if self.project.mark_rendering(c.id, c.rev)? {
                flight.jobs.push(job);
                self.emit(RenderEvent::SegmentStarted {
                    segment_id: c.id,
                    chapter_id: c.chapter_id,
                });
            }
            return Ok(false);
        }
        if let Some(ms) = self.cache.probe(&prepared.key) {
            let info = ReadyInfo {
                model_id: self.project.model_for_key(&prepared.key)?,
                model_profile: Some(prepared.profile),
                render_key: Some(prepared.key),
                duration_ms: ms,
            };
            return self
                .ready(c.id, c.chapter_id, c.rev, &info, true)
                .map(|()| false);
        }
        let cost = match kind {
            EngineKind::Local => 0,
            EngineKind::Volc => {
                cloud_cost_micro(billable_chars(&c.text_spoken), self.engines.price)
            }
        };
        if kind == EngineKind::Volc {
            self.refresh_spend()?;
            // 同一份音频可能还有未加入上一波的订阅句，未知账单不能靠重新排章绕过。
            if let Some(&message) = self.cloud.blocked.get(&prepared.key) {
                self.give_up(job.id, job.chapter_id, job.rev, message)?;
                return Ok(false);
            }
            if self
                .cloud
                .retry_expired(&prepared.key, self.engines.throttle.policy())
            {
                self.restore_source(&job);
                self.engine_unavailable(kind, "云端重试已超过总时限，请稍后继续".into());
                return Ok(false);
            }
            if self.over_limit(cost) {
                self.restore_source(&job);
                self.spend_limit_hit();
                return Ok(false);
            }
        }
        if !self.project.mark_rendering(c.id, c.rev)? {
            // 选中之后被另一条连接改过或删掉：下一轮重新选
            return Ok(false);
        }
        // 先持久化，再把请求交给异步引擎。写入失败时不能发送，也不能留下合成中。
        let charge_id = if kind == EngineKind::Volc {
            match self.project.reserve_cloud_request(
                &prepared.key,
                billable_chars(&c.text_spoken),
                cost,
            ) {
                Ok(id) => Some(id),
                Err(error) => {
                    self.restore_source(&job);
                    self.project.mark_pending(c.id, c.rev)?;
                    return Err(error);
                }
            }
        } else {
            None
        };
        self.emit(RenderEvent::SegmentStarted {
            segment_id: c.id,
            chapter_id: c.chapter_id,
        });
        self.submit(job, prepared, engine, kind, cost, charge_id);
        Ok(true)
    }

    fn submit(
        &mut self,
        job: Job,
        prepared: Prepared,
        engine: Arc<dyn Synth>,
        kind: EngineKind,
        cost: u64,
        charge_id: Option<String>,
    ) {
        let Prepared { key, profile, req } = prepared;
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        let now = Instant::now();
        if kind == EngineKind::Volc {
            self.cloud.submit(&key, now);
        }
        if self.in_flight.is_empty() {
            self.stall.started(now);
        }
        let (abort, registration) = AbortHandle::new_pair();
        self.reserved_micro = self.reserved_micro.saturating_add(cost);
        let request = RequestId {
            key: key.clone(),
            ticket,
        };
        let dispatch = charge_id.map(|id| (id, Arc::new(AtomicBool::new(false))));
        let gate = dispatch.clone();
        let work = Abortable::new(
            async move {
                if let Some((id, gate)) = gate {
                    engine
                        .synthesize_cloud(
                            req,
                            id,
                            Box::new(move || !gate.swap(true, Ordering::AcqRel)),
                        )
                        .await
                } else {
                    engine.synthesize(req).await
                }
            },
            registration,
        );
        self.futures
            .push(Box::pin(async move { (request, work.await) }));
        self.in_flight.insert(
            key,
            InFlight {
                jobs: vec![job],
                profile,
                ticket,
                abort,
                dispatch,
                engine: kind,
                cost,
                started: now,
            },
        );
    }

    pub(crate) fn prepare(
        &self,
        c: &RenderCandidate,
        voice: String,
        kind: EngineKind,
        language: &str,
        engine: &dyn Synth,
    ) -> Prepared {
        let seed = segment_seed(self.book_seed, &c.text_spoken, c.nonce);
        let emotional = engine.supports_emotion(&voice);
        let req = self.request(c, voice, language, seed, emotional);
        let style = engine.style_key(&req);
        let profile = match kind {
            EngineKind::Local => self.model_profile.clone(),
            EngineKind::Volc => CLOUD_PROFILE_VOLC.to_string(),
        };
        let key = render_key(&KeyParts {
            text_spoken: &c.text_spoken,
            voice_id: &req.voice_id,
            voice_version: VOICE_VERSION,
            language: c.lang.as_code(),
            seed,
            model_profile: &profile,
            style: style.as_deref(),
            engine: kind,
        });
        Prepared { key, profile, req }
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

    /// 卡住检测到点：在飞请求还在、这段时间没有句子完成，就通知一次。
    fn check_stall(&mut self) {
        if let Some(since_ms) = self.stall.fire(!self.in_flight.is_empty(), Instant::now()) {
            self.emit(RenderEvent::RenderStalled { since_ms });
        }
    }

    /// 没事可做且没有在飞请求时发一次 Idle（进度事件先发完）。
    fn check_idle(&mut self) {
        // 云端退避中还会回来取句，不算空闲；云端暂停已经通知过，本机做完就算空闲
        let busy = self.paused
            || self.engine_down
            || !self.in_flight.is_empty()
            || self.engines.throttle.deadline().is_some();
        if busy || self.idle_sent || self.progress_dirty {
            return;
        }
        self.idle_sent = true;
        self.emit(RenderEvent::Idle);
    }
}
