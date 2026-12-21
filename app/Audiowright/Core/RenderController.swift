// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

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
    /// 到上限时本书的上限（微元）：低于设置里的每本书上限时，说明只是还没确认费用。
    var spendLimitMicro: UInt64?
    /// 本机选角独占推理资源，远程选角仍可试听已确定的本机声音。
    private(set) var isHeldForCasting = false
    private var waitingForReview = false
    private var remoteCasting = false
    private var limitedToLocal: Bool { waitingForReview || remoteCasting }
    /// 渲染卡住：距上次进展的毫秒数；有新进展时清掉。
    var stalledSinceMs: UInt64?

    @ObservationIgnored private let engine: any TtsEngine
    @ObservationIgnored private var renderer: Renderer?
    @ObservationIgnored private var lifecycleTail: Task<Void, Never>?
    @ObservationIgnored private var desiredProfile: RenderProfile
    @ObservationIgnored private var desiredVoice: String?
    /// 云端选项与凭据；nil 时用不带云端的 Renderer.start（测试、冒烟）。
    @ObservationIgnored private(set) var cloud: CloudRenderOptions?
    @ObservationIgnored private var desiredCloud: CloudRenderOptions?
    @ObservationIgnored private let secrets: (any SecretStore)?
    /// 下一次 reconcile 必须重启（朗读模式变了、应用了选角：渲染器只在启动时读这些）。
    @ObservationIgnored private var forceRestart = false
    /// 选角运行时暂停渲染；选角结束后只在这里记着的暂停才自动继续。
    @ObservationIgnored var pausedForCasting = false
    /// 渲染器自己因云端被拦 / 花费到上限暂停：重启后不保持暂停（用户已处理）。
    @ObservationIgnored var pausedForAlert = false
    /// 手动暂停独立于选角、启动窗口和云端提示，只有用户继续才清除。
    @ObservationIgnored private var manuallyPaused = false
    /// 渲染器的代次：旧渲染器关掉后迟到的事件不再处理。
    @ObservationIgnored private var generation = 0
    /// 测试钩子：渲染器已建好、还没改状态时调用（用来复现启动时的事件竞态）。
    @ObservationIgnored var afterRendererStarted: (@MainActor () async -> Void)?
    /// 测试钩子：渲染器在后台建好、还没赋值时调用（复现赋值之前的事件竞态）。
    @ObservationIgnored var beforeRendererAssigned: (@MainActor () async -> Void)?
    /// 启动渲染器的次数（测试用来确认真的重启了）。
    @ObservationIgnored private(set) var launchCount = 0
    @ObservationIgnored private var closed = false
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
        return await serially { await self.reconcile() }
    }

    /// 无条件重启（朗读模式变了、应用了选角、换成本机声音后）。
    @discardableResult
    func restart() async -> Bool {
        forceRestart = true
        return await serially { await self.reconcile() }
    }

    /// 关闭：等前面排着的操作做完，停掉渲染器（在飞的句子取消并改回待合成）；之后不再启动。
    func shutdown() async {
        closed = true
        await serially { await self.stopRenderer() }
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
    private func reconcile() async -> Bool {
        guard !closed else {
            await stopRenderer()
            return false
        }
        let target = desiredProfile
        let voice = desiredVoice.flatMap { $0 == store.voiceID ? nil : $0 }
        desiredVoice = nil
        let cloudTarget = limitedToLocal && desiredCloud?.volc != nil ? nil : desiredCloud
        let force = forceRestart
        forceRestart = false
        if renderer != nil, target == profile, voice == nil, cloudTarget == cloud, !force { return true }
        lastError = nil
        await stopRenderer()
        var stale = false
        if let voice { stale = await store.writeVoice(voice) }
        // 每次启动前都按当前档位核对一次：项目关着时档位变了（改了内存上限、8 GB 机器自动降档），
        // 打开时也要把旧档位合成的句子标过时。档位一致时 UPDATE 命中 0 行，不写库。
        stale = await markStale(unless: target) || stale
        profile = target
        cloud = cloudTarget
        clearAlerts()
        guard !closed else { return false }
        do {
            try await launch()
        } catch {
            lastError = "渲染器没有启动：\(CoreErrorText.message(error))"
            return false
        }
        if stale { await store.refreshAfterStaleChange() }
        return true
    }

    /// 别的档位合成的就绪句标过时，按当前档位重做（只改通道数不影响）。返回是否真的标了句子。
    private func markStale(unless target: RenderProfile) async -> Bool {
        let project = store.project
        let id = target.modelID.rawValue
        do {
            let changed = try await Task.detached { try project.markStaleUnlessProfile(modelProfile: id) }.value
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
        let config = RendererConfig(concurrency: UInt32(max(profile.lanes, 1)), voiceIdDefault: store.voiceID,
                                    lookahead: 8, modelProfile: profile.modelID.rawValue)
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
        launchCount += 1
        await afterRendererStarted?()
        // 启动期间事件可能已经把状态改成暂停（云端被拦、到上限）或不可用：只从“已停止”改成合成中
        if state == .stopped { state = .running }
        // 启动期间可能刚好点了暂停或开始选角，聚焦前按最新状态判断。
        if manuallyPaused || castingBlocksRendering { pauseRenderer() }
        // 当前章只聚焦（渲染器优先做它的待合成句），不进持久队列，也不会重试失败句
        focus(chapter: store.selectedChapterID)
    }

    private func stopRenderer() async {
        guard let r = renderer else { return }
        renderer = nil
        generation += 1
        await r.shutdown()
        state = .stopped
    }

    // MARK: - 选角期间

    private var castingBlocksRendering: Bool {
        isHeldForCasting || (waitingForReview && !remoteCasting) || (limitedToLocal && cloud?.volc != nil)
    }

    /// 新导入的多人书还没有确认声音，只在远程选角开始后预热本机旁白。
    func waitForCastingReview() {
        waitingForReview = true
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
        if state == .paused, !manuallyPaused, resumeBlockedReason == nil { resume() }
    }

    /// 预热只使用已加载的句子。未锁定台词、未分配声音的角色和云端覆盖都等审核。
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
        // 在飞的句子以库里的“合成中”为准（渲染器提交前先写库，事件要晚 100 毫秒才到）
        let project = store.project
        let deadline = ContinuousClock.now + drainTimeout
        while renderer != nil, ContinuousClock.now < deadline {
            let rendering = try? await Task.detached { try project.bookRenderStatus().rendering }.value
            if rendering ?? 0 == 0 { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        guard renderer != nil else { return true }
        eventLog.note("casting_drain_timeout")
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
        let shouldResume = pausedForCasting && !manuallyPaused && resumeBlockedReason == nil
        pausedForCasting = false
        if shouldResume { resume() }
    }

    // MARK: - 排队

    func enqueueChapter(_ id: Int64) async { await blocking { try $0.enqueueChapter(chapterId: id) } }
    func enqueueVolume(_ id: Int64) async { await blocking { try $0.enqueueVolume(volumeId: id) } }
    /// “生成有声书”：全书朗读的章按顺序排队。
    func enqueueBook() async { await blocking { try $0.enqueueBook() } }

    func regenerate(_ segmentID: Int64) async {
        if limitedToLocal, store.segment(segmentID).map(stableLocalSegment) != true {
            lastError = "请在选角审核后再重新合成这句"
            return
        }
        store.failureReasons[segmentID] = nil
        await blocking(bulk: false) { try $0.regenerate(segmentId: segmentID) }
    }

    /// 删掉不被任何句子引用的缓存文件，在渲染线程上做（不会和正在写的文件冲突）。
    func gcCache() async throws -> CacheGcStats {
        guard let r = renderer else { throw RendererError.Stopped(message: "渲染器没有在运行") }
        return try await Task.detached { try r.gcCache() }.value
    }

    /// 试听计划：这些句子在“换一版”之后优先合成，结果进正常缓存（非阻塞）。
    func enqueuePreview(_ ids: [Int64]) {
        // 导入时台词也会挂到默认旁白。与核心的按章试听一致，只有已分配的非旁白角色
        // 或手动锁定的本机台词能提前试听，不能仅凭角色 ID 非空判断。
        let allowed = limitedToLocal && store.narrationMode == .multi ? ids.filter { id in
            guard let line = store.segment(id), line.kind == .dialogue else { return true }
            return store.character(line.characterId)?.isNarrator == false || stableLocalSegment(line)
        } : ids
        guard !allowed.isEmpty else { return }
        renderer?.enqueuePreview(segmentIds: allowed)
        if state == .idle { state = .running }
    }

    /// 播放等到这一句：渲染器从这句起优先做（非阻塞，只发消息）。
    func hintPlayback(_ segmentID: Int64) {
        // 普通播放提示会连带取后面八句，预热期间只允许单句。
        if limitedToLocal {
            if let segment = store.segment(segmentID), stableLocalSegment(segment) { enqueuePreview([segmentID]) }
            return
        }
        renderer?.hintPlayback(segmentId: segmentID)
    }

    /// 当前章：渲染器优先做这一章里待合成 / 过时的句子（不入队、不碰失败句）。
    /// 同时会唤醒空闲的渲染循环，所以改字之后也用它让渲染器重新取句。
    func focus(chapter: Int64?) {
        renderer?.focusChapter(chapterId: limitedToLocal ? nil : chapter)
        guard remoteCasting, chapter != nil, chapter == store.selectedChapterID, !castingBlocksRendering else { return }
        let ids = Array(store.segments.lazy.filter {
            ($0.status == .pending || $0.status == .stale) && self.stableLocalSegment($0)
        }.prefix(24).map(\.id))
        if !ids.isEmpty { enqueuePreview(ids) }
    }

    func pause() {
        manuallyPaused = true
        pauseRenderer()
    }

    private func pauseRenderer() {
        guard let renderer else { return }
        renderer.pause()
        state = .paused
    }

    /// 不能继续渲染的原因（按钮置灰并显示）；nil = 可以继续。
    var resumeBlockedReason: String? {
        if isHeldForCasting { return "选角进行中，合成已暂停；选角结束后自动继续" }
        if castingBlocksRendering { return "正在等待选角确认，暂时不能继续合成" }
        if cloudBlock != nil { return "有句子用到云端声音但云端用不了：先换成本机声音或去设置" }
        if spendLimitMessage != nil { return "云端费用还没确认或已到上限：先处理上方的提示" }
        return nil
    }

    func resume() {
        guard !castingBlocksRendering else { return }
        manuallyPaused = false
        pausedForCasting = false
        pausedForAlert = false
        renderer?.resume()
        if renderer != nil { state = .running }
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
        renderer?.cancelChapter(chapterId: id)
        scheduleQueueRefresh()
    }

    func cancelAll() {
        renderer?.cancelAll()
        scheduleQueueRefresh()
    }

    private func blocking(bulk: Bool = true, _ call: @escaping @Sendable (Renderer) throws -> some Sendable) async {
        guard !bulk || !limitedToLocal else {
            lastError = "选角期间只预热本机旁白和已确认的声音，请稍后再批量合成"
            return
        }
        guard let r = renderer else {
            lastError = closed ? "项目已经关闭" : "渲染器没有在运行，请先点“重试连接”"
            return
        }
        do {
            _ = try await Task.detached { try call(r) }.value
            // 只把“队列已空”改回合成中；暂停、引擎不可用要等用户继续 / 重试
            if state == .idle { state = .running }
            lastError = nil
        } catch {
            lastError = CoreErrorText.message(error)
        }
        scheduleQueueRefresh()
    }

    // MARK: - 事件

    private func handle(_ events: [CoreEvent]) {
        store.apply(events)
        for event in events {
            eventLog.record(event)
            switch event {
            case let .progress(q, r, f):
                queued = q
                ready = r
                failed = f
            case .idle:
                if state == .running { state = .idle }
            case .engineUnavailable(let message):
                state = .engineUnavailable(message)
            case .storageUnavailable(let message):
                state = .storageUnavailable(message)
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
                let fresh = try await Task.detached { try project.queue() }.value
                if fresh != queue {
                    queue = fresh
                    volumeSummaries = Self.group(fresh)
                }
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
