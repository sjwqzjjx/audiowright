// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 一本书的选角任务：开始 / 暂停 / 续跑、进度与最近台词、审核（新角色、合并建议）与应用。
/// CastingRunner 的事件在选角线程上来，按顺序派发到主线程处理。
@Observable
@MainActor
final class CastingStore {
    enum Phase: Equatable {
        case idle, running
        /// 已暂停（用户暂停、网络错误……）；原因为中文。
        case paused(String?)
        case review
    }

    let store: ProjectStore
    private(set) var phase: Phase = .idle
    private(set) var done: UInt32 = 0
    private(set) var total: UInt32 = 0
    private(set) var recent: [RecentLine] = []
    private(set) var engineLabel = ""
    private(set) var review: CastingReview?
    /// 审核时不要的新角色（名字）。
    var rejected: Set<String> = []
    /// 审核时接受的合并建议。
    var acceptedMerges: Set<MergeSuggestion> = []
    var error: String?
    private(set) var lastApplied: ApplyCastingResult?

    /// 选角开始 / 结束时通知（暂停、继续渲染器）。true = 开始跑。
    @ObservationIgnored var onActiveChanged: ((Bool) -> Void)?
    /// 选角真正调用 LLM 之前等它做完（等渲染器在飞的句子合成完，LLM 与 TTS 不同时驻留）。
    @ObservationIgnored var beforeRun: (@MainActor () async -> Void)?
    /// 打开书时读到“进行中”但不是本窗口启动的（另一个窗口正在选角）：只显示文字，按钮不可用。
    private(set) var runningElsewhere = false
    @ObservationIgnored private var runner: CastingRunner?
    /// 显示“运行中”但任务还没建好时点了暂停：任务建好后补发。
    @ObservationIgnored private var pendingPause = false
    /// 书已关：等清空期间关书或换书时，启动作废。
    @ObservationIgnored private var closed = false
    /// 运行中的附加说明（例如等合成中的句子超时，选角照常开始）。
    var notice: String?
    @ObservationIgnored private var startedAt: ContinuousClock.Instant?
    @ObservationIgnored private var batchesAtStart: UInt32 = 0
    @ObservationIgnored private var secondsPerBatch: Double = 10

    init(store: ProjectStore) { self.store = store }

    var isRunning: Bool { phase == .running }
    var fraction: Double { total == 0 ? 0 : Double(done) / Double(total) }

    /// 预计剩余：跑过的批按实测平均，还没跑完第一批时按引擎的粗略每批耗时。
    var remaining: Duration? {
        guard phase == .running, total > done else { return nil }
        let left = Double(total - done)
        if let startedAt, done > batchesAtStart {
            let elapsed = ContinuousClock.now - startedAt
            let per = Double(elapsed.components.seconds) / Double(done - batchesAtStart)
            return .seconds(per * left)
        }
        return total > 0 ? .seconds(secondsPerBatch * left) : nil
    }

    /// 打开书时读任务状态：待审核 / 暂停时读审核内容（App 崩溃遗留的“进行中”读成暂停）。
    func load() async {
        let project = store.project
        do {
            let job = try await Task.detached { try project.castingJob() }.value
            guard let job else {
                phase = .idle
                return
            }
            engineLabel = job.engineLabel
            switch job.state {
            case .running:
                phase = .running
                runningElsewhere = runner == nil
            case .paused: phase = .paused(job.error)
            case .pendingReview: phase = .review
            }
            if phase != .running { await loadReview() }
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    // MARK: - 运行

    func start(engine: any LlmEngine, label: String, secondsPerBatch: Double, scope: CastingScope = .book) async {
        await launch(label: label, secondsPerBatch: secondsPerBatch) { project, listener in
            try CastingRunner.start(project: project, scope: scope, engine: engine, engineLabel: label, listener: listener)
        }
    }

    /// 从暂停处续跑（可以换引擎）。
    func resume(engine: any LlmEngine, label: String, secondsPerBatch: Double) async {
        await launch(label: label, secondsPerBatch: secondsPerBatch) { project, listener in
            try CastingRunner.resume(project: project, engine: engine, listener: listener)
        }
    }

    private func launch(label: String, secondsPerBatch: Double,
                        make: @escaping @Sendable (Project, CastingListener) throws -> CastingRunner) async {
        guard runner == nil, phase != .running else { return }
        error = nil
        let bridge = CastingBridge { [weak self] event in self?.handle(event) }
        let project = store.project
        let previous = phase
        // 先置“运行中”再建任务：等待期间主线程可能已经处理了任务的终态事件
        engineLabel = label
        self.secondsPerBatch = secondsPerBatch
        startedAt = .now
        batchesAtStart = done
        recent = []
        review = nil
        phase = .running
        runningElsewhere = false
        pendingPause = false
        notice = nil
        onActiveChanged?(true)
        await beforeRun?()
        guard phase == .running, !closed else { return }
        do {
            let made = try await Task.detached { try make(project, bridge) }.value
            if phase == .running, !closed {
                runner = made
                if pendingPause { made.pause() }
                pendingPause = false
            } else {
                Task.detached { await made.shutdown() }
            }
        } catch {
            self.error = CoreErrorText.message(error)
            phase = previous
            onActiveChanged?(false)
        }
    }

    func pause() {
        if let runner {
            runner.pause()
        } else if phase == .running {
            pendingPause = true
        }
    }

    /// 运行中：取消（清空草稿）；暂停 / 待审核：放弃任务。
    func cancel() async {
        if let runner {
            runner.cancel()
            return
        }
        let project = store.project
        do {
            try await Task.detached { try project.discardCasting() }.value
            reset()
            // 暂停 / 待审核时放弃：告诉外面选角结束了（多人导入在等它，要照常合成）
            onActiveChanged?(false)
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    func handle(_ event: CastingEvent) {
        switch event {
        case let .progress(d, t, lines):
            done = d
            total = t
            recent = Array(lines.suffix(5))
        case let .paused(reason):
            phase = .paused(reason)
            finishRunner()
            Task { await loadReview() }
        case .readyForReview:
            phase = .review
            finishRunner()
            Task { await loadReview() }
        case .cancelled:
            reset()
            finishRunner()
        }
    }

    private func finishRunner() {
        if let r = runner {
            runner = nil
            Task.detached { await r.shutdown() }
        }
        onActiveChanged?(false)
    }

    private func reset() {
        phase = .idle
        done = 0
        total = 0
        recent = []
        review = nil
        rejected = []
        acceptedMerges = []
    }

    /// 关闭项目前：停掉运行中的任务（记为已暂停，下次可续跑）。还在等渲染器清空、任务没建好时，
    /// 让启动作废，并断开对 AppModel 的回调（之后的渲染器属于别的书）。
    func shutdown() async {
        closed = true
        onActiveChanged = nil
        beforeRun = nil
        if runner == nil, phase == .running, !runningElsewhere { phase = .paused(nil) }
        guard let r = runner else { return }
        runner = nil
        await r.shutdown()
    }

    // MARK: - 审核

    func loadReview() async {
        let project = store.project
        do {
            let fresh = try await Task.detached { try project.castingReview() }.value
            review = fresh
            let names = Set(fresh.characters.map(\.name))
            rejected = rejected.intersection(names)
            acceptedMerges = acceptedMerges.filter { names.contains($0.from) }
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    func toggleReject(_ name: String) {
        if rejected.contains(name) { rejected.remove(name) } else { rejected.insert(name) }
    }

    func toggleMerge(_ m: MergeSuggestion) {
        if acceptedMerges.contains(m) { acceptedMerges.remove(m) } else { acceptedMerges.insert(m) }
    }

    /// 接受全部合并建议、保留全部新角色。
    func acceptAll() {
        rejected = []
        acceptedMerges = Set(review?.mergeSuggestions ?? [])
    }

    /// 应用审核结果：建角色、改说话人与情绪、给没有声音的角色配声音；书切到多人模式。
    func apply(localOnly: Bool) async -> Bool {
        let decision = CastingDecision(rejectedCharacters: Array(rejected).sorted(),
                                       acceptedMerges: Array(acceptedMerges))
        let options = VoiceAssignOptions(narratorVoiceId: nil, localOnly: localOnly)
        let project = store.project
        do {
            lastApplied = try await Task.detached { try project.applyCasting(decision: decision, options: options) }.value
            reset()
            await store.reloadVoiceAndCharacters()
            return true
        } catch {
            self.error = CoreErrorText.message(error)
            return false
        }
    }
}

/// 选角线程 → 主线程：按到达顺序派发（DispatchQueue.main 保序）。
final class CastingBridge: CastingListener, @unchecked Sendable {
    private let sink: @MainActor (CastingEvent) -> Void

    init(sink: @escaping @MainActor (CastingEvent) -> Void) { self.sink = sink }

    func onEvent(event: CastingEvent) {
        let sink = sink
        DispatchQueue.main.async { MainActor.assumeIsolated { sink(event) } }
    }
}
