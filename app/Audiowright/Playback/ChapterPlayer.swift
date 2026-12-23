// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import Foundation
import Observation

/// 播放器对外的回调：提示渲染器优先做某句、找下一个朗读章、切到下一章（让制作页跟着换章）、
/// 某句渲染器现在不会合成的原因（例如选角期间的台词；nil = 会合成）。
struct PlayerHooks {
    var hint: @MainActor (Int64) -> Void
    var nextChapter: @MainActor (Int64) -> Int64?
    var chapterChanged: @MainActor (Int64) async -> Void
    var blockedReason: @MainActor (Int64) -> String? = { _ in nil }
}

/// 一章的播放：后台拉 ChapterStream 的块排进 AudioOutput，普通播放预取 2 块，调音时改为短队列；
/// 按时间线算当前句（跟读高亮）。拉到“等待渲染”时提示渲染器，播完已排的音频就进入缓冲，
/// 补上后从停下处接着播。章末自动进下一个朗读章，混音窗口打开时停在章末。
///
/// `tick()` 由 30 Hz 定时器调用（离线测试里手动调）：更新位置与当前句、补预取、检测章末与欠载。
@Observable
@MainActor
final class ChapterPlayer {
    enum State: Equatable { case stopped, playing, paused, buffering }

    static let rates: [Float] = [1.0, 1.25, 1.5, 2.0]
    nonisolated static let blockMs: UInt32 = 2_000
    static let prefetch = 2
    static let mixBlockMs: UInt32 = 125
    static let retryInterval: Duration = .milliseconds(300)
    static let timelineRefreshInterval: Duration = .seconds(1)
    /// 跳过提示显示多久。
    static let skipNoticeDuration: Duration = .seconds(6)
    /// 等点中的句子合成时，多久查一次它好了没有。
    static let pendingPollInterval: Duration = .milliseconds(300)
    static let pendingText = "正在合成这一句…"

    private(set) var state: State = .stopped
    private(set) var chapterID: Int64?
    private(set) var positionMs: UInt64 = 0
    private(set) var durationMs: UInt64 = 0
    /// false：时间线只含已就绪前缀，总时长还会变长。
    private(set) var durationKnown = false
    private(set) var currentSegmentID: Int64?
    private(set) var rate: Float = 1
    /// 正在等哪一句合成（缓冲时界面显示）。
    private(set) var waitingFor: Int64?
    /// 点播目标尚未进入连续可播的时间线，等前面的句子和目标都就绪再从目标开始。
    private(set) var pendingTarget: Int64?
    /// 播到一句渲染器现在不会合成的句子：停在它上面，播放条显示原因（不转圈）。点播放会再试一次。
    private(set) var blockedNotice: String?
    /// 刚跳过的合成失败句（播放条短暂提示“第 N 句合成失败，已跳过 · 重试”）。
    private(set) var skipNotice: SkippedSegment?
    var error: String?

    @ObservationIgnored let project: Project
    @ObservationIgnored let output: AudioOutput
    @ObservationIgnored var hooks: PlayerHooks
    /// 每次 tick 后调用（NowPlaying 用）。
    @ObservationIgnored var onTick: (() -> Void)?
    /// 当前流已拉到的音频总长（测试核对用）。
    @ObservationIgnored private(set) var deliveredMs: UInt64 = 0

    @ObservationIgnored private var fetcher: BlockFetcher?
    @ObservationIgnored private(set) var timeline: PlaybackTimeline?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var blocks: [Scheduled] = []
    @ObservationIgnored private var scheduledFrames: Int64 = 0
    @ObservationIgnored private var mixEditing = false
    /// 已提示过的缺素材说明，播放途中有变化才再提示。
    @ObservationIgnored private var soundNotice: String?
    @ObservationIgnored private var mixTask: Task<Void, Never>?
    @ObservationIgnored private var mixDirty = false
    @ObservationIgnored private var pendingFormat: AudioBlock?
    @ObservationIgnored private var fetching = false
    @ObservationIgnored private var inflight: Task<Void, Never>?
    @ObservationIgnored private var ended = false
    @ObservationIgnored private var wantsPlay = false
    @ObservationIgnored private var retryAt: ContinuousClock.Instant?
    @ObservationIgnored private var lastHint: Int64?
    @ObservationIgnored private var lastTimelineRefresh: ContinuousClock.Instant?
    @ObservationIgnored private var timelineTask: Task<Void, Never>?
    /// 上一块的结束位置（换流后清空）；新块起点对不上说明流换了计划（前面有句子换一版、改字）。
    @ObservationIgnored private var lastBlockEndMs: UInt64?
    /// 时间线查询在飞时又需要刷新：查完再查一次。
    @ObservationIgnored private var timelineDirty = false
    /// 本次打开起播的位置：起播点之前的失败句不提示。
    @ObservationIgnored private var openedAtMs: UInt64 = 0
    /// 已经提示过的跳过句（换流时清空）。
    @ObservationIgnored private var noticedSkips: Set<Int64> = []
    @ObservationIgnored private var skipNoticeUntil: ContinuousClock.Instant?
    @ObservationIgnored private var pendingPollAt: ContinuousClock.Instant?
    @ObservationIgnored private var pendingTask: Task<Void, Never>?
    /// 停在哪一句（`blockedNotice` 非空时有效）。
    @ObservationIgnored private var blockedSegment: Int64?
    /// 取块时流停在这句、渲染器说它现在不会合成：先不拉块，已排的音频照常播；
    /// 重试时和播完时（underrun）都重新问一次原因，原因解除了就接着等它合成。
    @ObservationIgnored private(set) var heldBackAt: Int64?
    @ObservationIgnored private var ticker: PlayerTicker?
    @ObservationIgnored private let ticking: Bool

    private struct Scheduled {
        let startFrame: UInt64
        let endMs: UInt64
        let firstFrame: Int64
        let frames: Int64
    }

    init(project: Project, output: AudioOutput, hooks: PlayerHooks, ticking: Bool = true) {
        self.project = project
        self.output = output
        self.hooks = hooks
        self.ticking = ticking
        output.onConfigurationChange = { [weak self] in
            guard let self else { return }
            Task { await self.routeChanged() }
        }
    }

    /// 音频设备切换后：引擎已被系统停掉，从当前位置重开流（保持播放 / 暂停）。
    func routeChanged() async {
        guard let chapter = chapterID, state != .stopped else { return }
        if pendingTarget != nil || blockedNotice != nil { return }
        await open(chapter: chapter, start: .ms(positionMs))
    }

    var isActive: Bool { state != .stopped }

    // MARK: - 打开与跳转

    /// 从某章 fromMs 开始播。
    func play(chapter: Int64, fromMs: UInt64 = 0) async {
        wantsPlay = true
        await open(chapter: chapter, start: .ms(fromMs))
    }

    /// 从某句开始播；这句还没合成时位置定到它、提示渲染器先做它，合成好后从它开始播。
    func play(segment: Int64, chapter: Int64) async {
        wantsPlay = true
        await open(chapter: chapter, start: .segment(segment))
    }

    /// 在当前章里跳到 ms，保持播放 / 暂停意图。
    func seek(toMs ms: UInt64) async {
        guard let chapter = chapterID else { return }
        await open(chapter: chapter, start: .ms(ms))
    }

    enum Start { case ms(UInt64), segment(Int64) }

    func open(chapter: Int64, start: Start) async {
        resetPipeline()
        deliveredMs = 0
        if chapterID != chapter {
            // 换章：总时长从新章重新算，不能沿用上一章的（apply 里的 max 只用于同一章内刷新）
            timeline = nil
            durationMs = 0
            durationKnown = false
        }
        chapterID = chapter
        state = wantsPlay ? .buffering : .paused
        error = nil
        await prepare(chapter: chapter, start: start, gen: generation)
    }

    /// 首次打开和点播轮询都按最新时间线决定等哪句，已就绪时直接使用这次查到的起点。
    private func prepare(chapter: Int64, start: Start, gen: Int) async {
        do {
            let line = try await BlockFetcher.timeline(project: project, chapter: chapter)
            guard gen == generation else { return }
            apply(line)
            if case .segment(let id) = start, !line.contains(id), !line.skipped.contains(where: { $0.segmentId == id }) {
                try await waitFor(target: id, chapter: chapter, in: line, gen: gen)
                return
            }
            pendingTarget = nil
            pendingPollAt = nil
            lastHint = nil
            let startMs = resolve(start, in: line)
            positionMs = startMs
            openedAtMs = startMs
            currentSegmentID = line.segment(at: startMs)
            let opened = try await BlockFetcher.open(project: project, chapter: chapter, startMs: startMs)
            let notice = await opened.soundNotice()
            guard gen == generation else { return }
            fetcher = opened
            soundNotice = notice
            if let notice { error = notice }
            startTimer()
            if mixDirty { await refreshMix() } else { pump() }
        } catch {
            guard gen == generation else { return }
            fail(error)
        }
    }

    private func resolve(_ start: Start, in line: PlaybackTimeline) -> UInt64 {
        switch start {
        // 时间线不完整时也限制在已就绪前缀内（再往后还没有音频）
        case .ms(let ms): return min(ms, line.durationMs)
        case .segment(let id):
            if let ms = line.start(of: id) { return ms }
            // 合成失败、播放时会跳过的句子：从它原来的位置（下一句的起点）开始
            if let skipped = line.skipped.first(where: { $0.segmentId == id }) { return skipped.atMs }
            return line.complete ? 0 : line.durationMs
        }
    }

    /// 目标已有缓存或将被跳过时，只需补齐前面的缺口。解除阻塞后仍从原目标起播。
    private func waitFor(target id: Int64, chapter: Int64, in line: PlaybackTimeline, gen: Int) async throws {
        guard let first = line.firstUnreadyID else {
            throw AudioError.Invalid(message: "这句已不在可播放的时间线中，请重新选择")
        }
        let project = project
        let needsAudio = try await Task.detached {
            let segment = try project.segment(id: id)
            guard segment.chapterId == chapter else {
                throw AudioError.Invalid(message: "这句已不在当前章，请重新选择")
            }
            if segment.status == .failed || segment.kind == .pause { return false }
            return try project.segmentAudioPath(segmentId: id) == nil
        }.value
        guard generation == gen else { return }
        currentSegmentID = id
        positionMs = line.durationMs
        if first != id, let reason = hooks.blockedReason(first) {
            holdBlocked(at: id, reason: "前面的句子受阻：" + reason)
            return
        }
        if needsAudio, let reason = hooks.blockedReason(id) {
            holdBlocked(at: id, reason: reason)
            return
        }
        pendingTarget = id
        let hint = needsAudio ? id : first
        if lastHint != hint {
            lastHint = hint
            hooks.hint(hint)
        }
        pendingPollAt = .now + Self.pendingPollInterval
        startTimer()
    }

    /// 等点中的句子：节流地重读时间线，它进了时间线（或合成失败、会被跳过）就从它开始播。
    private func pollPending() {
        guard let id = pendingTarget, let chapter = chapterID, pendingTask == nil else { return }
        if let at = pendingPollAt, ContinuousClock.now < at { return }
        let gen = generation
        pendingTask = Task {
            await prepare(chapter: chapter, start: .segment(id), gen: gen)
            if gen == generation { pendingTask = nil }
        }
    }

    // MARK: - 播放控制

    func pause() {
        wantsPlay = false
        guard state == .playing || state == .buffering else { return }
        if state == .playing { output.pause() }
        state = .paused
    }

    /// 继续：已排的音频还没播完就直接播，否则等新块到来。
    func resume() {
        guard let chapter = chapterID else { return }
        wantsPlay = true
        if blockedNotice != nil, let id = blockedSegment {
            // 停在不会合成的句子上：从它重新打开（还不行就再停下并说明）。
            // 只有已排音频全部播完才会停在这里（见 underrun / receive），重开不会丢掉没播的音频。
            blockedNotice = nil
            let gen = generation
            Task {
                guard gen == generation else { return }
                await open(chapter: chapter, start: .segment(id))
            }
            return
        }
        if state == .stopped {
            Task { await seek(toMs: 0) }
            return
        }
        guard state == .paused else { return }
        if ended, scheduledFrames <= output.playedFrames {
            finish(chapter: chapter)
            return
        }
        if scheduledFrames > output.playedFrames, (try? output.play()) != nil {
            state = .playing
        } else {
            state = .buffering
        }
        pump()
    }

    func stop() {
        resetPipeline()
        wantsPlay = false
        state = .stopped
        currentSegmentID = nil
        positionMs = 0
        ticker?.stop()
        ticker = nil
        onTick?()
    }

    /// 关闭项目时：停下并放掉音频引擎。
    func shutdown() {
        stop()
        output.shutdown()
    }

    func setRate(_ value: Float) {
        let nearest = Self.rates.min { abs($0 - value) < abs($1 - value) } ?? 1
        rate = nearest
        output.rate = nearest
        onTick?()
    }

    // MARK: - 调音试听

    private var blockMs: UInt32 { mixEditing ? Self.mixBlockMs : Self.blockMs }

    func setMixEditing(_ active: Bool) {
        guard mixEditing != active else { return }
        mixEditing = active
        // 进入调音时丢弃长队列，退出时回到当前混音的精确响度。
        guard fetcher != nil else { return }
        if active || output.channels == 2 || mixTask != nil {
            requestMixRefresh()
        } else {
            pump()
        }
    }

    /// 保存、撤销或重做音轨后调用。合并在途编辑，跳转、停播和关书优先。
    func refreshMix() async {
        requestMixRefresh()
        await mixTask?.value
    }

    private func requestMixRefresh() {
        guard let chapter = chapterID, state != .stopped, pendingTarget == nil, blockedNotice == nil else { return }
        mixDirty = true
        guard fetcher != nil, mixTask == nil else { return }
        let gen = generation
        mixTask = Task {
            defer { if gen == generation { mixTask = nil } }
            while gen == generation, mixDirty {
                mixDirty = false
                do {
                    async let timeline = BlockFetcher.timeline(project: project, chapter: chapter)
                    let fresh = try await BlockFetcher.open(project: project, chapter: chapter, startMs: 0)
                    let line = try await timeline
                    let notice = await fresh.soundNotice()
                    // 旧队列在准备期间照常出声，只在新首块就绪后切换。
                    while gen == generation, !mixDirty, blockedNotice == nil {
                        let block = try await fresh.next(maxMs: blockMs, from: cursor)
                        guard gen == generation, !mixDirty, blockedNotice == nil else { break }
                        guard let first = try cursor.remaining(block) else { continue }
                        mixTask = nil
                        replaceMix(fresh, line: line, first: first, notice: notice)
                        return
                    }
                } catch {
                    guard gen == generation, !mixDirty else { continue }
                    // 新素材不可用时继续播原快照。
                    self.error = "试听更新失败：\(CoreErrorText.message(error))"
                    pump()
                }
            }
        }
    }

    private func replaceMix(_ fresh: BlockFetcher, line: PlaybackTimeline, first: AudioBlock, notice: String?) {
        let previousHint = lastHint
        let previousSkips = noticedSkips
        resetPipeline()
        lastHint = previousHint
        noticedSkips = previousSkips
        fetcher = fresh
        apply(line)
        soundNotice = notice
        error = notice
        deliveredMs = 0
        positionMs = first.startMs
        currentSegmentID = line.segment(at: positionMs)
        state = wantsPlay ? .buffering : .paused
        receive(first)
        onTick?()
    }

    private var cursor: PlaybackCursor {
        let played = output.playedFrames
        guard let block = blocks.last(where: { $0.firstFrame <= played }) else {
            return PlaybackCursor(frame: positionMs, rate: 1_000)
        }
        let offset = min(played - block.firstFrame, block.frames)
        return PlaybackCursor(frame: block.startFrame + UInt64(offset), rate: UInt32(output.sampleRate))
    }

    // MARK: - tick

    func tick() {
        guard let chapter = chapterID else { return }
        guard blockedNotice == nil else { return }
        if pendingTarget != nil {
            pollPending()
            onTick?()
            return
        }
        let played = output.playedFrames
        updatePosition(played: played)
        if played >= scheduledFrames, let pendingFormat {
            self.pendingFormat = nil
            blocks.removeAll()
            scheduledFrames = 0
            state = wantsPlay ? .buffering : .paused
            receive(pendingFormat)
        } else if state == .playing, played >= scheduledFrames, !blocks.isEmpty || ended {
            if ended {
                finish(chapter: chapter)
                return
            }
            underrun()
        }
        maybeRefreshTimeline()
        pump()
        onTick?()
    }

    /// 等在飞的拉取全部做完（测试用）。
    func settle() async {
        while true {
            if let task = mixTask {
                await task.value
            } else if let task = pendingTask {
                await task.value
            } else if let task = timelineTask {
                await task.value
            } else if fetching, let task = inflight {
                await task.value
            } else {
                return
            }
        }
    }

    private func updatePosition(played: Int64) {
        guard let block = blocks.last(where: { $0.firstFrame <= played }) else { return }
        let offset = min(played - block.firstFrame, block.frames)
        let ms = (block.startFrame + UInt64(offset)) * 1_000 / UInt64(output.sampleRate)
        positionMs = min(ms, block.endMs)
        let current = timeline?.segment(at: positionMs)
        if current != currentSegmentID { currentSegmentID = current }
        noticeSkips()
    }

    /// 播过了被跳过的失败句所在的位置：提示一次（几秒后自动消失）。
    private func noticeSkips() {
        if let until = skipNoticeUntil, ContinuousClock.now >= until {
            skipNotice = nil
            skipNoticeUntil = nil
        }
        guard let line = timeline, state == .playing else { return }
        let passed = line.skipped.last {
            $0.atMs >= openedAtMs && $0.atMs <= positionMs && !noticedSkips.contains($0.segmentId)
        }
        guard let passed else { return }
        for s in line.skipped where s.atMs <= positionMs { noticedSkips.insert(s.segmentId) }
        skipNotice = passed
        skipNoticeUntil = .now + Self.skipNoticeDuration
    }

    /// 播放条上的提示：“第 N 句合成失败，已跳过”。
    static func skipText(_ s: SkippedSegment) -> String { "第 \(s.segmentIndex) 句合成失败，已跳过" }

    /// 点了提示里的“重试”或关掉提示。
    func dismissSkipNotice() {
        skipNotice = nil
        skipNoticeUntil = nil
    }

    /// 已排的音频播完但流在等渲染：停下输出、从停下处重新计数，等新块。
    /// 等的是一句不会合成的句子：直接停下并说明，不进入缓冲。
    private func underrun() {
        output.reset()
        positionMs = blocks.last?.endMs ?? positionMs
        blocks = []
        scheduledFrames = 0
        // 停下前重新判断：已排音频播放期间选角可能已经确认
        if let id = heldBackAt, let reason = hooks.blockedReason(id) {
            holdBlocked(at: id, reason: reason)
        } else {
            releaseHeldBack()
            state = .buffering
        }
    }

    /// 拦着的原因解除了：照常等这句合成（提示渲染器、按间隔重试）。
    private func releaseHeldBack() {
        guard let id = heldBackAt else { return }
        heldBackAt = nil
        waitingFor = id
        lastHint = id
        hooks.hint(id)
    }

    /// 停在一句不会合成的句子上：不再拉块、不提示渲染器，界面显示原因。
    private func holdBlocked(at id: Int64, reason: String) {
        heldBackAt = nil
        pendingTarget = nil
        pendingPollAt = nil
        blockedSegment = id
        blockedNotice = reason
        waitingFor = nil
        retryAt = nil
        wantsPlay = false
        state = .paused
        onTick?()
    }

    private func finish(chapter: Int64) {
        positionMs = blocks.last?.endMs ?? positionMs
        durationMs = positionMs
        durationKnown = true
        // 调音时停在章末，不跳到下一章。
        if !mixEditing, let next = hooks.nextChapter(chapter) {
            resetPipeline()
            state = .buffering
            Task {
                await hooks.chapterChanged(next)
                guard self.wantsPlay else { return }
                await self.play(chapter: next)
            }
        } else {
            stop()
            // 末尾可能已经全部预取，换一版后不会再收到能触发刷新的音频块。
            // 自然播完再对齐当前工程时长，下一次跳转或关书会让这次查询失效。
            refreshTimeline(force: true)
        }
    }

    // MARK: - 拉块

    private func pump() {
        guard !fetching, !ended, pendingFormat == nil, blockedNotice == nil, let fetcher, state != .stopped else { return }
        if let retryAt, ContinuousClock.now < retryAt { return }
        if let id = heldBackAt {
            // 按重试间隔重新问一次：还拦着就继续等，解除了就接着拉块
            guard hooks.blockedReason(id) == nil else {
                retryAt = .now + Self.retryInterval
                return
            }
            releaseHeldBack()
        }
        let played = output.playedFrames
        // 仅保留当前块和后面的块。队列耗尽时留最后一块供缓冲和章末对齐。
        while blocks.count > 1, blocks[1].firstFrame <= played { blocks.removeFirst() }
        let ahead = blocks.filter { $0.firstFrame + $0.frames > played }.count
        guard ahead <= (mixEditing ? 1 : Self.prefetch) else { return }
        let maxMs = blockMs
        fetching = true
        let gen = generation
        inflight = Task {
            let result: Result<AudioBlock, Error>
            do { result = .success(try await fetcher.next(maxMs: maxMs)) } catch { result = .failure(error) }
            // 混音块才可能有素材在途中读不出。
            var notice: String?
            if case .success(let block) = result, block.channels == 2 { notice = await fetcher.soundNotice() }
            guard gen == self.generation else { return }
            self.fetching = false
            if let notice, notice != self.soundNotice {
                self.soundNotice = notice
                self.error = notice
            }
            switch result {
            case .success(let block): self.receive(block)
            case .failure(let error): self.fail(error)
            }
        }
    }

    private func receive(_ block: AudioBlock) {
        switch block.state {
        case .audio:
            retryAt = nil
            if waitingFor != nil {
                waitingFor = nil
                lastTimelineRefresh = nil
            }
            enqueue(block)
            pump()
        case .waitingForRender(let id):
            if let reason = hooks.blockedReason(id) {
                // 已排的音频照常播完，播完时（underrun）再判断一次；什么都没排就立刻停下
                waitingFor = nil
                if state == .buffering, output.playedFrames >= scheduledFrames {
                    holdBlocked(at: id, reason: reason)
                } else {
                    heldBackAt = id
                    retryAt = .now + Self.retryInterval
                }
                return
            }
            waitingFor = id
            retryAt = .now + Self.retryInterval
            if lastHint != id {
                lastHint = id
                hooks.hint(id)
            }
        case .end:
            ended = true
            if !durationKnown, let last = blocks.last { durationMs = max(durationMs, last.endMs) }
            // 从章末起播（没有剩余音频）：直接结束
            if blocks.isEmpty, state == .buffering, let chapter = chapterID { finish(chapter: chapter) }
        }
    }

    private func enqueue(_ block: AudioBlock) {
        let sampleRate = Double(block.sampleRate)
        if sampleRate != output.sampleRate || block.channels != output.channels {
            // 补齐前缀时采样率可能改变，先播完旧格式，再切图并排入新格式的首块。
            if !blocks.isEmpty {
                pendingFormat = block
                return
            }
            do { try output.prepare(sampleRate: sampleRate, channels: block.channels) } catch { return fail(error) }
        }
        guard let buffer = PCM.buffer(f32le: block.pcmF32le, sampleRate: sampleRate, channels: block.channels)
        else { return fail(AudioOutputError.format) }
        let frames = Int64(buffer.frameLength)
        blocks.append(Scheduled(startFrame: block.startFrame, endMs: block.endMs, firstFrame: scheduledFrames, frames: frames))
        scheduledFrames += frames
        deliveredMs += block.endMs - block.startMs
        output.schedule(buffer)
        let jumped = lastBlockEndMs.map { $0 != block.startMs } ?? false
        lastBlockEndMs = block.endMs
        if let line = timeline {
            if jumped || block.endMs > line.durationMs {
                // 流按新计划出块（前面的句子换了一版、改了字）：时间线立刻重读，否则高亮跟错句
                refreshTimeline(force: true)
            } else if !line.complete, block.endMs > line.lastEndMs {
                refreshTimeline()
            }
        }
        if state == .buffering, wantsPlay {
            do {
                try output.play()
                state = .playing
            } catch {
                fail(error)
            }
        }
    }

    // MARK: - 时间线

    private func apply(_ line: PlaybackTimeline) {
        timeline = line
        durationKnown = line.complete
        durationMs = line.complete ? line.durationMs : max(line.durationMs, durationMs)
    }

    /// 时间线不完整、播到它的末尾附近时重读（节流）。
    private func maybeRefreshTimeline() {
        guard let line = timeline, !line.complete else { return }
        if let last = lastTimelineRefresh, ContinuousClock.now - last < Self.timelineRefreshInterval { return }
        guard positionMs + UInt64(Self.blockMs) * 2 >= line.lastEndMs else { return }
        refreshTimeline()
    }

    /// 重读时间线（新句子就绪了）。拉到的块越过已知时间线时立刻调用，否则高亮会停在旧前缀的最后一句。
    /// `force`：查询在飞时记下来，查完再查一次（这次查询可能早于计划变化）。
    private func refreshTimeline(force: Bool = false) {
        guard let chapter = chapterID else { return }
        guard timelineTask == nil else {
            if force { timelineDirty = true }
            return
        }
        timelineDirty = false
        lastTimelineRefresh = .now
        let gen = generation
        timelineTask = Task {
            let fresh = try? await BlockFetcher.timeline(project: self.project, chapter: chapter)
            guard gen == self.generation else { return }
            self.timelineTask = nil
            if let fresh {
                self.apply(fresh)
                self.updatePosition(played: self.output.playedFrames)
            }
            if self.timelineDirty { self.refreshTimeline(force: true) }
        }
    }

    // MARK: - 内部

    private func resetPipeline() {
        generation += 1
        mixTask?.cancel()
        mixTask = nil
        mixDirty = false
        pendingFormat = nil
        output.reset()
        fetcher = nil
        blocks = []
        scheduledFrames = 0
        fetching = false
        inflight = nil
        ended = false
        retryAt = nil
        waitingFor = nil
        lastHint = nil
        lastTimelineRefresh = nil
        timelineTask = nil
        timelineDirty = false
        lastBlockEndMs = nil
        noticedSkips = []
        pendingTarget = nil
        pendingTask = nil
        pendingPollAt = nil
        blockedNotice = nil
        blockedSegment = nil
        heldBackAt = nil
    }

    private func fail(_ error: Error) {
        self.error = "播放出错：\(CoreErrorText.message(error))"
        resetPipeline()
        state = .stopped
    }

    private func startTimer() {
        guard ticking, ticker == nil else { return }
        let t = PlayerTicker(interval: 1.0 / 30) { [weak self] in self?.tick() }
        t.start()
        ticker = t
    }
}
