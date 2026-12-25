// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

extension Renderer {
    /// 同步命令需等待 Rust 渲染线程应答。在后台队列上等待，避免占用 Swift 协作线程池。
    func performBlocking<T: Sendable>(_ call: @escaping @Sendable (Renderer) throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { result in
            DispatchQueue.global(qos: .utility).async {
                result.resume(with: Result { try call(self) })
            }
        }
    }
}

/// 渲染队列面板的一卷：卷内排过队的章。
struct VolumeQueueSummary: Identifiable, Equatable {
    let id: String
    let title: String
    let ready: UInt32
    let total: UInt32
    let chapters: [QueuedChapter]

    var fraction: Double { total == 0 ? 0 : Double(ready) / Double(total) }
}

/// 一个项目的渲染器包装：启动 / 停止、排队、暂停继续、取消、换一版；
/// 事件经 EventCoalescer 合并后交给 ProjectStore 并更新计数和队列。
/// Renderer 的阻塞方法（enqueue_* / regenerate）一律放后台线程。
@Observable
@MainActor
final class RenderController {
    enum State: Equatable {
        case stopped, running, paused, idle, engineUnavailable(String)
        /// 存放位置不可用（磁盘满、外置盘断开、只读）：渲染已暂停，用户处理后点“重试”。
        case storageUnavailable(String)
    }

    let store: ProjectStore
    private(set) var profile: RenderProfile
    var state: State = .stopped
    var queued: UInt32 = 0
    var ready: UInt32 = 0
    var failed: UInt32 = 0
    var queue: [QueuedChapter] = []
    var volumeSummaries: [VolumeQueueSummary] = []
    var lastError: String?
    /// 最近的渲染事件（诊断包用，不含文字）。
    @ObservationIgnored private(set) var eventLog = RenderEventLog()
    /// 有句子要用云端声音但被拦下（只用本机 / 没配置火山）：渲染已暂停，等用户处理。
    var cloudBlock: CloudBlock?
    /// 本书云端花费到了上限：渲染已暂停。
    var spendLimitMessage: String?
    /// 云端不可用或持续限流（`CoreEvent.cloudPaused`）：核心只暂停了云端句子，本机照常合成。
    /// 存的是界面文字（`CoreErrorText.cloudPause`）。
    /// 点“继续”（`resumeCloud` / `resume`）清掉。
    var cloudPausedMessage: String?
    /// 到上限时本书的上限（微元）：低于设置里的每本书上限时，说明只是还没确认费用。
    var spendLimitMicro: UInt64?
    /// 本机选角独占推理资源，远程选角仍可试听已确定的本机声音。
    private(set) var isHeldForCasting = false
    private var waitingForReview = false
    private var remoteCasting = false
    var limitedToLocal: Bool { waitingForReview || remoteCasting }
    /// 工程库的连接可能已经失效（外置盘断开过）：重试时要重新打开工程，见 `AppModel.retryRendering`。
    private(set) var needsReopen = false
    /// 渲染卡住：距上次进展的毫秒数；有新进展时清掉。
    var stalledSinceMs: UInt64?

    @ObservationIgnored private let engine: any TtsEngine
    @ObservationIgnored private var renderer: Renderer?
    @ObservationIgnored private var lifecycleTail: Task<Void, Never>?
    @ObservationIgnored var desiredProfile: RenderProfile
    /// 模型目录没有响应时的说明（见 RenderController+Models）。成品保留，读到后自动换上。
    var modelNotice: String?
    /// 模型版本已更新、但仍用旧版本成品的句数；由用户决定要不要重做。
    var outdatedLines: UInt32 = 0
    @ObservationIgnored var waitingForModels = false
    /// 正在接受切换：旧渲染器不再取新句，免得按旧声音继续合成、付费。
    @ObservationIgnored private var switchHolds = 0
    /// 确认切换期间扣住的句子（见 holdCloud），内部重启后沿用。
    @ObservationIgnored private(set) var heldCloudLines: [Int64] = []
    /// 撤销 / 重做切换档位时还原 App 偏好，返回应使用的档位。
    @ObservationIgnored var restoreSettings: (@MainActor (SettingsStep) async -> RenderProfile?)?
    @ObservationIgnored private var desiredVoice: String?
    /// 云端选项与凭据；nil 时用不带云端的 Renderer.start（测试、冒烟）。
    @ObservationIgnored private(set) var cloud: CloudRenderOptions?
    @ObservationIgnored private var desiredCloud: CloudRenderOptions?
    @ObservationIgnored private let secrets: (any SecretStore)?
    /// 下一次 reconcile 必须重启（朗读模式变了、应用了选角：渲染器只在启动时读这些）。
    @ObservationIgnored private var forceRestart = false
    /// 选角运行时暂停渲染；选角结束后只在这里记着的暂停才自动继续。
    @ObservationIgnored var pausedForCasting = false
    /// 渲染器自己因云端被拦 / 花费到上限暂停：内部重启后仍保持，用户继续或处理提示后才清。
    @ObservationIgnored var pausedForAlert = false
    /// 低内存档逐句回听期间暂停渲染（见 RenderController+Readback）。
    var isHeldForReadback = false
    /// 是回听暂停的：回听结束后只自动继续这种暂停。
    @ObservationIgnored var pausedForReadback = false
    /// 播放判定用的句子快照（没加载的章，后台读库填充，见 RenderController+Playback）。
    @ObservationIgnored var playbackLookup: [Int64: PlaybackLookup] = [:]
    @ObservationIgnored var playbackLookupPending: Set<Int64> = []
    /// 手动暂停独立于选角、启动窗口和云端提示，只有用户继续才清除。
    @ObservationIgnored private(set) var manuallyPaused = false
    /// 多人演播刚导入（或放弃了导入后的选角）：还没开始合成，等用户选角或点“继续渲染”。
    private(set) var pausedAfterImport = false
    /// 渲染器的代次：旧渲染器关掉后迟到的事件不再处理。
    @ObservationIgnored private var generation = 0
    /// 测试钩子：渲染器已建好、还没改状态时调用（用来复现启动时的事件竞态）。
    @ObservationIgnored var afterRendererStarted: (@MainActor () async -> Void)?
    /// 测试钩子：渲染器在后台建好、还没赋值时调用（复现赋值之前的事件竞态）。
    @ObservationIgnored var beforeRendererAssigned: (@MainActor () async -> Void)?
    /// 最近一次启动时带给核心的暂停状态（测试用来确认启动时就已暂停，没有先派发的空档）。
    @ObservationIgnored private(set) var lastLaunchPause: (paused: Bool, cloudPaused: Bool)?
    /// 只恢复本机、云端保持暂停的自动继续次数（测试用）。
    @ObservationIgnored private(set) var localResumeCount = 0
    /// 内部重启时等在飞云端请求做完再停的次数（测试用；关闭项目不等）。
    @ObservationIgnored private(set) var settlingStopCount = 0
    /// 启动渲染器的次数（测试用来确认真的重启了）。
    @ObservationIgnored private(set) var launchCount = 0
    @ObservationIgnored private(set) var closed = false
    /// 内部重启时旧渲染器的事件可能没处理完：启动后重读句子状态。
    @ObservationIgnored private var missedEvents = false
    /// 队列查询次数（测试用来确认只在抽屉打开时查、且节流）。
    @ObservationIgnored private(set) var queueQueryCount = 0
    /// 队列抽屉是否打开；关着时不查队列，打开时立刻查一次。
    var queueVisible = false {
        didSet { if queueVisible && !oldValue { scheduleQueueRefresh() } }
    }
    /// 队列查询最小间隔（每章两个 COUNT 子查询，全书排队后很重）。
    @ObservationIgnored var queueRefreshInterval: Duration = .seconds(1)
    @ObservationIgnored private var lastQueueQuery: ContinuousClock.Instant?
    @ObservationIgnored private var queueRefreshQueued = false
    @ObservationIgnored private var refreshingQueue = false

    init(store: ProjectStore, engine: any TtsEngine, profile: RenderProfile, cloud: CloudRenderOptions? = nil,
         secrets: (any SecretStore)? = nil) {
        self.store = store
        self.engine = engine
        self.profile = profile
        desiredProfile = profile
        self.cloud = cloud
        desiredCloud = cloud
        self.secrets = secrets
    }

    var isRunning: Bool { renderer != nil }
    var fraction: Double { queued == 0 ? 0 : Double(ready) / Double(queued) }

    /// 统计读取需要等待调度器。换项目或重启期间丢弃过期的快照。
    func cloudMetrics() async -> CloudRenderMetrics? {
        guard !closed, let current = renderer else { return nil }
        let token = generation
        let metrics = await Task.detached { try? current.cloudMetrics() }.value
        guard !Task.isCancelled, !closed, token == generation, current === renderer else { return nil }
        return metrics
    }

    // MARK: - 生命周期（串行）
    //
    // 启动、换配置、换声音、关闭都排进同一条任务链，一个做完再做下一个，同一项目不会同时有两个
    // Renderer（否则 start 抛 Busy）。换配置 / 换声音只记下“想要的状态”，轮到执行时再和当前状态比较：
    // 连点多次时排在前面、还没开始的请求直接用最新的值，后面的变成空操作。关闭之后不会再启动。

    /// 启动渲染器并聚焦当前章。失败时写 lastError，返回 false。
    @discardableResult
    func start() async -> Bool { await serially { await self.reconcile() } }

    /// 换档位或通道数（profile 与当前相同时什么也不做）。模型变了时，旧档位合成的句子按新模型重做。
    @discardableResult
    func apply(profile: RenderProfile) async -> Bool {
        desiredProfile = profile
        let running = await serially { await self.reconcile() }
        // 设置改了（例如模型目录修好了）但档位没变：引擎不可用的渲染器要显式 resume 才会再试
        if running, state.isUnavailable { resume() }
        return running
    }

    /// 换旁白声音：先停渲染器，再写库（已就绪句标过时），再按新声音启动。
    /// 顺序不能反：旧渲染器只在启动时读一次书的声音，还在跑时会把过时句按旧声音从缓存标回就绪。
    @discardableResult
    func changeVoice(_ id: String) async -> Bool {
        desiredVoice = id
        return await serially { await self.reconcile() }
    }

    /// 云端设置改了（只用本机、火山配置、单价）：按新选项重启渲染器（相同时什么也不做）。
    @discardableResult
    func apply(cloud options: CloudRenderOptions) async -> Bool {
        desiredCloud = options
        // 用户改了云端设置：云端提示由新渲染器重新判定
        return await serially { await self.reconcile(clearingAlerts: true) }
    }

    /// 同一条生命周期队列中完成核对、写库和重启。先结清在途云端句，避免旧绑定抢先写回。
    func changeBindings(_ operation: @escaping @MainActor () async throws -> RenderProfile?) async -> Bool {
        // 立即停止取新句，不等前面排着的操作
        switchHolds += 1
        renderer?.pause()
        return await serially {
            guard !self.closed else { return false }
            await self.stopRenderer(settlingCloud: true)
            self.switchHolds -= 1
            var committed = false
            do {
                if let target = try await operation() { self.desiredProfile = target }
                await self.store.reloadVoiceAndCharacters()
                committed = true
            } catch {
                self.store.banner = CoreErrorText.message(error)
            }
            _ = await self.reconcile()
            await self.store.refreshAfterStaleChange()
            return committed
        }
    }

    var keepReadyAudio = false

    /// 历史可能改变默认声音或朗读模式。停掉旧渲染器再恢复，避免旧配置抢先写入。
    func replayEdit(revision: Int64, redo: Bool) async -> Bool {
        await serially {
            guard !self.closed else { return false }
            await self.stopRenderer(settlingCloud: true)
            let step = await self.replayStep(revision: revision, redo: redo)
            let done = await self.store.write { project in
                try project.replayEdit(revision: revision, redo: redo)
                return true
            }
            // 档位和句子一起还原，否则紧接着的启动会按新档位把刚恢复的成品又标过时
            if done == true, let step, let target = await self.restoreSettings?(step) {
                self.desiredProfile = target
            }
            await self.store.reloadVoiceAndCharacters()
            _ = await self.reconcile()
            return done == true
        }
    }

    /// 无条件重启（朗读模式变了、应用了选角、换成本机声音后）。
    /// clearingAlerts：用户已处理云端提示（换成本机声音）时为 true；其余内部重启保留提示与暂停。
    @discardableResult
    func restart(clearingAlerts: Bool = false) async -> Bool {
        forceRestart = true
        return await serially { await self.reconcile(clearingAlerts: clearingAlerts) }
    }

    /// 关闭：等前面排着的操作做完，停掉渲染器（在飞的句子取消并改回待合成）；之后不再启动。
    func shutdown() async {
        closed = true
        await serially { await self.stopRenderer() }
        eventLog.clear()
        clearPlaybackLookups()
    }

    private func serially<T: Sendable>(_ op: @escaping @MainActor () async -> T) async -> T {
        let previous = lifecycleTail
        let task = Task { @MainActor in
            await previous?.value
            return await op()
        }
        lifecycleTail = Task { _ = await task.value }
        return await task.value
    }

    /// 让渲染器达到想要的状态：没在跑就启动；档位或声音变了就停、改、再启动。
    /// 内部重启（撤销 / 重做、换声音、换档位、应用选角）保留云端暂停、花费上限等提示和暂停，
    /// 只有用户点“继续”或处理了提示（clearingAlerts）才清掉。
    private func reconcile(clearingAlerts: Bool = false) async -> Bool {
        guard !closed else {
            await stopRenderer()
            return false
        }
        let target = await resolveModels()
        guard !closed else {
            await stopRenderer()
            return false
        }
        let voice = desiredVoice.flatMap { $0 == store.voiceID ? nil : $0 }
        desiredVoice = nil
        let cloudTarget = limitedToLocal && desiredCloud?.volc != nil ? nil : desiredCloud
        let force = forceRestart
        forceRestart = false
        if renderer != nil, target == profile, voice == nil, cloudTarget == cloud, !force { return true }
        lastError = nil
        // 内部重启：已发出的云端请求等它做完（不白白放弃、重复付费）
        await stopRenderer(settlingCloud: true)
        var stale = false
        if let voice { stale = await store.writeVoice(voice) }
        // 每次启动前都按当前档位核对一次：项目关着时档位变了（改了内存上限、8 GB 机器自动降档），
        // 打开时也要把旧档位合成的句子标过时。档位一致时 UPDATE 命中 0 行，不写库。
        if !keepReadyAudio { stale = await markStale(unless: target) || stale }
        await countOutdated(target)
        profile = target
        cloud = cloudTarget
        if clearingAlerts { clearAlerts() } else { stalledSinceMs = nil }
        guard !closed else { return false }
        do {
            try await launch()
        } catch {
            lastError = "渲染器没有启动：\(CoreErrorText.message(error))"
            return false
        }
        if stale || missedEvents { await store.refreshAfterStaleChange() }
        missedEvents = false
        return true
    }

    /// 别的模型合成的就绪句标过时，按当前档位重做（只改通道数、只换快照不影响）。返回是否真的标了句子。
    private func markStale(unless target: RenderProfile) async -> Bool {
        let project = store.project
        let keys = target.judgeableKeys
        guard !keys.isEmpty else { return false }
        do {
            let changed = try await Task.detached {
                try keys.reduce(UInt32(0)) { try $0 + project.markStaleUnlessProfile(modelProfile: $1) }
            }.value
            return changed > 0
        } catch {
            lastError = "换模型后没能标记要重做的句子：\(CoreErrorText.message(error))"
            return false
        }
    }

    private func launch() async throws {
        generation += 1
        let current = generation
        let listener = EventCoalescer { [weak self] events in
            guard let self, self.generation == current else { return }
            self.handle(events)
        }
        // 暂停状态在启动时就交给核心，第一次取句之前生效：内部重启不会先派发云端请求，
        // 回听占用时也不会先拉起 TTS 工作进程
        let startPaused = shouldStayPaused
        let cloudPaused = cloudPausedMessage != nil
        lastLaunchPause = (startPaused, cloudPaused)
        let config = RendererConfig(concurrency: UInt32(max(profile.lanes, 1)), voiceIdDefault: store.voiceID,
                                    lookahead: 8, modelProfile: profile.presetKey,
                                    startPaused: startPaused, cloudPaused: cloudPaused, cloneModelProfile: profile.cloneKey,
                                    heldCloud: heldCloudLines)
        let project = store.project
        let engine = engine
        let cloud = cloud
        let secrets = secrets
        let made = try await Task.detached {
            if let cloud, let secrets {
                return try Renderer.startWithCloud(project: project, engine: engine, listener: listener, config: config,
                                                   cloud: cloud, secrets: secrets)
            }
            return try Renderer.start(project: project, engine: engine, listener: listener, config: config)
        }.value
        await beforeRendererAssigned?()
        renderer = made
        if heldCloudLines != config.heldCloud { made.holdCloud(segmentIds: heldCloudLines) }
        launchCount += 1
        await afterRendererStarted?()
        // 启动期间事件可能已经把状态改成暂停（云端被拦、到上限）或不可用：只从“已停止”改成合成中
        if state == .stopped { state = .running }
        // 启动期间状态可能又变了（点了暂停、开始或结束选角、回听结束、点了继续），聚焦前按最新状态对齐。
        // 保留下来的云端被拦 / 花费上限提示：新渲染器同样停住，等用户处理。
        if shouldStayPaused {
            pauseRenderer()
        } else if startPaused {
            resumeInternally()
        } else if cloudPaused, cloudPausedMessage == nil {
            made.resume()
        }
        // 当前章只决定排队的先后，没排队的章不会因为打开就合成
        focus(chapter: store.selectedChapterID)
    }

    /// 要不要让渲染器停着：手动暂停、选角、云端提示的暂停、回听占用。
    private var shouldStayPaused: Bool {
        switchHolds > 0 || manuallyPaused || castingBlocksRendering || pausedForAlert || isHeldForReadback
    }

    /// 内部重启时最多等在飞的云端请求这么久，到点还没回来的按已发出放弃并提示。
    static let cloudSettleTimeoutMs: UInt64 = 15_000

    /// 停掉渲染器。settlingCloud：内部重启（撤销、换声音、换档位、应用选角），
    /// 已发出的云端请求等它做完再停，结果照常进缓存、记花费；关闭项目时不等，直接放弃。
    private func stopRenderer(settlingCloud: Bool = false) async {
        guard let r = renderer else { return }
        renderer = nil
        generation += 1
        if settlingCloud {
            settlingStopCount += 1
            let abandoned = await r.shutdownSettlingCloud(timeoutMs: Self.cloudSettleTimeoutMs)
            if abandoned > 0 {
                eventLog.note("cloud_abandoned_on_restart")
                lastError = Self.abandonedCloudNotice(abandoned)
            }
            // 旧渲染器刚做完的句子，事件可能还没送到就不再处理了：启动后重读界面里的句子状态
            missedEvents = true
        } else {
            await r.shutdown()
        }
        state = .stopped
    }

    /// 内部重启时没等到结果的云端请求：已按已发出计入花费，告诉用户。
    static func abandonedCloudNotice(_ count: UInt32) -> String {
        "重启合成时有 \(count) 句云端请求没等到结果，已按已发出计入 \(count) 句的花费，这些句子会重新合成"
    }

    // MARK: - 选角期间

    var castingBlocksRendering: Bool {
        isHeldForCasting || (waitingForReview && !remoteCasting) || (limitedToLocal && cloud?.volc != nil)
    }

    /// 新导入的多人书还没有确认声音，选角期间只有播放、试听才合成已确定的本机声音。
    func waitForCastingReview() {
        waitingForReview = true
    }

    /// 多人演播导入后停着不合成，和用户手动暂停一样，点“继续渲染”就能开始。
    func pauseAfterImport() {
        manuallyPaused = true
        pausedAfterImport = true
        pauseRenderer()
        finishCastingReview()
    }

    /// 导入后第一次整书选角：从“等用户操作”转为“等选角审核”。用户已经自己继续过渲染时返回 false。
    func beginImportCasting() -> Bool {
        guard pausedAfterImport else { return false }
        pausedAfterImport = false
        manuallyPaused = false
        waitForCastingReview()
        return true
    }

    func beginRemoteCasting() {
        remoteCasting = true
        updateCastingPolicy()
    }

    func finishCastingReview(restarting: Bool = false) {
        waitingForReview = false
        remoteCasting = false
        if !restarting { updateCastingPolicy() }
    }

    /// 已经提交的本机合成无需排空。带付费通道的渲染器先停止取句，再异步切换配置。
    private func updateCastingPolicy() {
        if castingBlocksRendering { pauseRenderer() }
        // 配置还在切换时也要排入串行链，由 reconcile 取最后一次的目标。
        if cloud?.volc != nil || desiredCloud?.volc != nil {
            Task { await start() }
            if castingBlocksRendering || cloud != desiredCloud && !limitedToLocal { return }
        }
        focus(chapter: store.selectedChapterID)
        if state == .paused, !manuallyPaused, resumeBlockedReason == nil { resumeInternally() }
    }

    /// 选角期间能不能先合成这句。未锁定台词、未分配声音的角色和云端覆盖都等审核。
    func stableLocalSegment(_ segment: SegmentInfo) -> Bool {
        if segment.kind == .dialogue {
            guard segment.speakerLocked, store.narrationMode == .multi,
                  segment.voiceOverride != nil || store.character(segment.characterId)?.voiceId != nil else { return false }
        } else if segment.kind != .narration && segment.kind != .heading {
            return false
        }
        let voice = store.effectiveVoice(segment)
        return VoiceCatalog.all.contains { $0.id == voice }
    }

    /// 选角开始：暂停渲染并保持（用户点的“继续”被拒），再等在飞的句子合成完（最多 drainTimeout），LLM 才开始。
    /// 返回是否等到清空（false = 超时，记进事件日志）。
    @discardableResult
    func holdForCasting(drainTimeout: Duration = .seconds(120)) async -> Bool {
        beginCastingHold()
        return await drainInFlight(timeout: drainTimeout, timeoutNote: "casting_drain_timeout") {
            self.isHeldForCasting
        }
    }

    /// 等在飞的句子合成完（最多 timeout）。返回是否等到清空。
    /// 在飞的句子以库里的“合成中”为准（渲染器提交前先写库，事件要晚 100 毫秒才到）。
    /// stillNeeded 返回 false（例如回听已经结束）或所在任务被取消时立即停止等待，返回 false。
    func drainInFlight(timeout: Duration, timeoutNote: String,
                       stillNeeded: @MainActor () -> Bool = { true }) async -> Bool {
        let project = store.project
        let deadline = ContinuousClock.now + timeout
        while renderer != nil, ContinuousClock.now < deadline {
            // 被取消后 Task.sleep 立即返回，不检查就会不停读库直到超时
            guard !Task.isCancelled, stillNeeded() else { return false }
            let rendering = try? await Task.detached { try project.bookRenderStatus().rendering }.value
            if rendering ?? 0 == 0 { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        guard renderer != nil else { return true }
        eventLog.note(timeoutNote)
        return false
    }

    /// 暂停并保持（同步部分）。用户已经暂停时不记为选角暂停，选角结束后也不自动继续。
    func beginCastingHold() {
        guard !isHeldForCasting else { return }
        isHeldForCasting = true
        if state != .paused, !state.isUnavailable {
            pauseRenderer()
            pausedForCasting = true
        }
    }

    /// 选角结束：放开；是选角暂停的才自动继续。
    func releaseCastingHold(keepLocalUntilReview: Bool = false) {
        if remoteCasting, !waitingForReview, !keepLocalUntilReview {
            remoteCasting = false
            updateCastingPolicy()
        }
        guard isHeldForCasting else { return }
        isHeldForCasting = false
        // 选角暂停的、此时仍在回听：交给回听结束时继续
        if pausedForCasting, isHeldForReadback { pausedForReadback = true }
        let shouldResume = pausedForCasting && !manuallyPaused && resumeBlockedReason == nil
        pausedForCasting = false
        if shouldResume { resumeInternally() }
    }

    // MARK: - 排队

    func enqueueChapter(_ id: Int64) async { await blocking { try $0.enqueueChapter(chapterId: id) } }
    func enqueueVolume(_ id: Int64) async { await blocking { try $0.enqueueVolume(volumeId: id) } }
    /// “生成有声书”：全书朗读的章按顺序排队。resuming：用户当场点的，解除自己的暂停。
    func enqueueBook(resuming: Bool = true) async { await blocking(resuming: resuming) { try $0.enqueueBook() } }

    /// 重新合成一句。返回没有受理的原因（可直接显示）；nil 表示已排进队列（用户自己的暂停随之解除），
    /// 但选角、回听或云端提示期间要等继续后才合成，等待原因见 playbackBlockedReason。
    @discardableResult
    func regenerate(_ segmentID: Int64) async -> String? {
        if limitedToLocal, store.segment(segmentID).map(stableLocalSegment) != true {
            let reason = "请在选角审核后再重新合成这句"
            lastError = reason
            return reason
        }
        let refused = await blocking(bulk: false) { try $0.regenerate(segmentId: segmentID) }
        if refused == nil { store.failureReasons[segmentID] = nil }
        return refused
    }

    /// 删掉不被任何句子引用的缓存文件，在渲染线程上做（不会和正在写的文件冲突）。
    func gcCache() async throws -> CacheGcStats {
        guard let r = renderer else { throw RendererError.Stopped(message: "渲染器没有在运行") }
        return try await r.performBlocking { try $0.gcCache() }
    }

    /// 试听计划：这些句子在“换一版”之后优先合成，结果进正常缓存（非阻塞）。
    /// 选角或云端暂停时，排除当前不能合成的句子。
    func enqueuePreview(_ ids: [Int64]) {
        guard limitedToLocal || cloudPausedMessage != nil else { return submitPreview(ids) }
        Task { submitPreview(await warmupAllowed(ids)) }
    }

    private func submitPreview(_ ids: [Int64]) {
        guard !ids.isEmpty, let renderer else { return }
        renderer.enqueuePreview(segmentIds: ids)
        if state == .idle { state = .running }
    }

    /// 选角期间能提前合成的句子（保持原顺序）。没加载的章从库里读句子再判定，不能因为查不到就放行。
    func warmupAllowed(_ ids: [Int64]) async -> [Int64] {
        guard limitedToLocal || cloudPausedMessage != nil else { return ids }
        let missing = ids.filter { store.segment($0) == nil }
        let project = store.project
        let fetched = missing.isEmpty ? [:] : await Task.detached {
            Dictionary(missing.compactMap { id in (try? project.segment(id: id)).map { (id, $0) } },
                       uniquingKeysWith: { a, _ in a })
        }.value
        return ids.filter { id in
            guard let segment = store.segment(id) ?? fetched[id] else { return false }
            return allowsLocalWarmup(segment) && !cloudPaused(for: segment)
        }
    }

    /// 选角期间这句能不能先用本机合成：试听、播放提示都走这一个判定。
    func allowsLocalWarmup(_ segment: SegmentInfo) -> Bool {
        !castingBlocksRendering && (!limitedToLocal || stableLocalSegment(segment))
    }

    /// 和核心 engine_for_voice 一致，未列入声音目录的火山音色也走云端。
    func cloudPaused(for segment: SegmentInfo) -> Bool {
        cloudPausedMessage != nil && store.effectiveVoice(segment).hasPrefix("volc:")
    }

    /// 播放等到这一句：渲染器从这句起优先做（非阻塞，只发消息）。
    func hintPlayback(_ segmentID: Int64) {
        // 普通播放提示会连带取后面八句，选角期间只允许单句。
        if limitedToLocal || cloudPausedMessage != nil { return enqueuePreview([segmentID]) }
        renderer?.hintPlayback(segmentId: segmentID)
    }

    /// 当前章：已经排队时优先做；没排队的章不合成（点目录、打开书都不会自己开始）。
    func focus(chapter: Int64?) {
        expirePlaybackLookups()
        renderer?.focusChapter(chapterId: limitedToLocal ? nil : chapter)
    }

    /// 改过这一章的内容：以前要求合成过并做完的重新合成改动的句子，没要求过的不动。
    func chapterEdited(_ id: Int64) {
        expirePlaybackLookups()
        guard !limitedToLocal else { return }
        renderer?.chapterEdited(chapterId: id)
    }

    /// 切换确认框打开期间扣住受影响的句子：用云端声音的先不合成，本机句照常。传空放开。
    /// 与暂停互不影响，用户原本暂停的不会因此恢复。
    func holdCloud(_ ids: [Int64]) {
        heldCloudLines = ids
        renderer?.holdCloud(segmentIds: ids)
    }

    func pause() {
        manuallyPaused = true
        pauseRenderer()
    }

    func pauseRenderer() {
        guard let renderer else { return }
        renderer.pause()
        state = .paused
    }

    /// 不能继续渲染的原因（按钮置灰并显示）；nil = 可以继续。
    var resumeBlockedReason: String? {
        if isHeldForCasting { return "选角进行中，合成已暂停；选角结束后自动继续" }
        if isHeldForReadback { return "逐句回听中，为避免内存不足暂停合成；回听结束后自动继续" }
        if castingBlocksRendering { return "正在等待选角确认，暂时不能继续合成" }
        if cloudBlock != nil { return "有句子用到云端声音但云端用不了：先换成本机声音或去设置" }
        if spendLimitMessage != nil { return "云端费用还没确认或已到上限：先处理上方的提示" }
        return nil
    }

    /// 用户点“继续渲染”。刚导入还没排过队时，从当前章开始合成。
    func resume() {
        let fresh = pausedAfterImport
        resumeQueue()
        guard fresh, !pausedAfterImport, let chapter = store.selectedChapterID else { return }
        Task { await enqueueChapter(chapter) }
    }

    /// 只恢复已有的队列，不加新的章。
    func resumeQueue() {
        guard !castingBlocksRendering, !isHeldForReadback else { return }
        cloudPausedMessage = nil
        manuallyPaused = false
        pausedAfterImport = false
        pausedForAlert = false
        resumeInternally()
    }

    /// 用户明确要求合成（渲染本章 / 整卷、重新合成、生成有声书）：自己点的暂停随之解除，
    /// 否则只排队不动。选角、回听、费用等要先处理的原因照样停着；云端暂停提示保留。
    private func resumeForRequest() {
        guard state == .paused, switchHolds == 0, resumeBlockedReason == nil else { return }
        manuallyPaused = false
        pausedAfterImport = false
        pausedForAlert = false
        resumeInternally()
    }

    /// 选角、回听结束后的自动继续：不是用户点的“继续”，云端暂停提示保留。
    /// 云端暂停时用一条“只恢复本机”的命令，核心里云端始终停着，没有先放开再补停的空档。
    func resumeInternally() {
        guard !castingBlocksRendering, !isHeldForReadback else { return }
        pausedForCasting = false
        guard let renderer else { return }
        if cloudPausedMessage != nil {
            renderer.resumeLocal()
            localResumeCount += 1
        } else {
            renderer.resume()
        }
        state = .running
    }

    /// 引擎不可用时界面上的“重试连接”：渲染器在跑就 resume，没启动起来就再启动一次。
    func retryConnection() async {
        guard !closed else { return }
        if renderer == nil {
            await start()
        } else {
            resume()
        }
    }

    /// “重试”按钮的文字：存放位置的问题不是“连接”。
    var retryTitle: String {
        if case .storageUnavailable = state { return "重试" }
        return "重试连接"
    }

    /// 需要用户点“重试连接”的状态：引擎不可用，或渲染器没启动起来。
    var needsRetry: Bool {
        if state.isUnavailable { return true }
        return state == .stopped && !closed
    }

    func cancelChapter(_ id: Int64) {
        guard let renderer else { return }
        renderer.cancelChapter(chapterId: id)
        showCancelled { $0.chapterId == id }
    }

    func cancelAll() {
        guard let renderer else { return }
        renderer.cancelAll()
        showCancelled { _ in true }
    }

    /// 点了取消立刻从面板去掉，不等下一次查库；随后的查询以数据库为准。
    private func showCancelled(_ matches: (QueuedChapter) -> Bool) {
        publish(queue.map { item in
            guard item.state == .queued, matches(item) else { return item }
            var next = item
            next.state = .cancelled
            return next
        })
        scheduleQueueRefresh()
    }

    /// 面板只列排队中和做完的章；取消掉的不再列出，否则取消全书后仍是上千行，像没取消一样。
    private func publish(_ fresh: [QueuedChapter]) {
        guard fresh != queue else { return }
        queue = fresh
        volumeSummaries = Self.group(fresh.filter { $0.state != .cancelled })
    }

    var hasQueuedChapters: Bool { queue.contains { $0.state == .queued } }

    /// 返回没有受理的原因，同时写进 lastError；nil 表示已受理。
    @discardableResult
    private func blocking(bulk: Bool = true, resuming: Bool = true,
                          _ call: @escaping @Sendable (Renderer) throws -> some Sendable) async -> String? {
        var refused: String?
        if bulk, limitedToLocal {
            refused = "选角期间不能批量合成，请在审核应用后再试"
        } else if let r = renderer {
            do {
                _ = try await r.performBlocking(call)
                // 引擎不可用要等用户重试
                if state == .idle { state = .running }
                if resuming { resumeForRequest() }
            } catch {
                refused = CoreErrorText.message(error)
            }
            scheduleQueueRefresh()
        } else {
            refused = closed ? "项目已经关闭" : "渲染器没有在运行，请先点“重试连接”"
        }
        lastError = refused
        return refused
    }

    // MARK: - 事件

    /// 处理一批渲染事件（测试里可直接注入）。
    func handle(_ events: [CoreEvent]) {
        store.apply(events)
        notePlaybackEvents(events)
        for event in events {
            eventLog.record(event)
            switch event {
            case let .progress(q, r, f):
                queued = q
                ready = r
                failed = f
            case .idle:
                if state == .running { state = .idle }
            case let .cloudPaused(reason, detail, limitedRequests):
                // 只暂停了云端：状态不变，本机进度照常（本机做完后核心照样发 Idle，状态行据此说明云端未完成）
                cloudPausedMessage = CoreErrorText.cloudPause(reason: reason, detail: detail,
                                                              limitedRequests: limitedRequests)
            case .engineUnavailable(let message):
                state = .engineUnavailable(message)
            case let .storageUnavailable(message, reopen):
                state = .storageUnavailable(message)
                needsReopen = reopen
            case .segmentStarted:
                if state == .idle { state = .running }
            default:
                handleAlert(event)
            }
        }
        scheduleQueueRefresh()
    }

    func scheduleQueueRefresh() {
        guard queueVisible else { return }
        queueRefreshQueued = true
        guard !refreshingQueue else { return }
        refreshingQueue = true
        Task { await drainQueueRefresh() }
    }

    private func drainQueueRefresh() async {
        let project = store.project
        while queueRefreshQueued && queueVisible {
            if let last = lastQueueQuery {
                let wait = last + queueRefreshInterval - .now
                if wait > .zero { try? await Task.sleep(for: wait) }
            }
            queueRefreshQueued = false
            queueQueryCount += 1
            lastQueueQuery = .now
            do {
                publish(try await Task.detached { try project.queue() }.value)
            } catch {
                lastError = "读取渲染队列失败：\(CoreErrorText.message(error))"
            }
        }
        refreshingQueue = false
    }

    /// 按卷名分组，保持队列顺序；没有卷的归“未分卷”。
    static func group(_ queue: [QueuedChapter]) -> [VolumeQueueSummary] {
        var order: [String] = []
        var buckets: [String: [QueuedChapter]] = [:]
        for item in queue {
            let key = item.volumeTitle ?? "未分卷"
            if buckets[key] == nil { order.append(key) }
            buckets[key, default: []].append(item)
        }
        return order.map { key in
            let items = buckets[key] ?? []
            return VolumeQueueSummary(id: key, title: key, ready: items.reduce(0) { $0 + $1.ready },
                                      total: items.reduce(0) { $0 + $1.total }, chapters: items)
        }
    }
}

extension RenderController.State {
    /// 引擎或存放位置不可用：渲染循环已暂停，要用户处理后重试。
    var isUnavailable: Bool {
        switch self {
        case .engineUnavailable, .storageUnavailable: true
        default: false
        }
    }
}
