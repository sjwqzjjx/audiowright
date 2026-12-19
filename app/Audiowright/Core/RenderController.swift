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
    enum State: Equatable { case stopped, running, paused, idle, engineUnavailable(String) }

    let store: ProjectStore
    private(set) var profile: RenderProfile
    var state: State = .stopped
    var queued: UInt32 = 0
    var ready: UInt32 = 0
    var failed: UInt32 = 0
    var queue: [QueuedChapter] = []
    var volumeSummaries: [VolumeQueueSummary] = []
    var lastError: String?

    @ObservationIgnored private let engine: any TtsEngine
    @ObservationIgnored private var renderer: Renderer?
    @ObservationIgnored private var queueRefreshQueued = false
    @ObservationIgnored private var refreshingQueue = false

    init(store: ProjectStore, engine: any TtsEngine, profile: RenderProfile) {
        self.store = store
        self.engine = engine
        self.profile = profile
    }

    var isRunning: Bool { renderer != nil }
    var fraction: Double { queued == 0 ? 0 : Double(ready) / Double(queued) }

    /// 启动渲染器并把当前章排进队列（打开项目默认只渲染当前章）。
    func start() async throws {
        guard renderer == nil else { return }
        let listener = EventCoalescer { [weak self] events in self?.handle(events) }
        let config = RendererConfig(concurrency: UInt32(max(profile.lanes, 1)), voiceIdDefault: store.voiceID,
                                    lookahead: 8, modelProfile: profile.modelID.rawValue)
        let project = store.project
        let engine = engine
        renderer = try await Task.detached {
            try Renderer.start(project: project, engine: engine, listener: listener, config: config)
        }.value
        state = .running
        if let chapter = store.selectedChapterID {
            focus(chapter: chapter)
            await enqueueChapter(chapter)
        }
    }

    /// 停掉渲染器（在飞的句子取消并改回待合成）。
    func shutdown() async {
        guard let r = renderer else { return }
        renderer = nil
        await r.shutdown()
        state = .stopped
    }

    /// 换配置：先停再起（同一项目只能有一个渲染器）。profile 为 nil 时沿用原档位（例如换了声音）。
    func restart(profile: RenderProfile?) async throws {
        await shutdown()
        if let profile { self.profile = profile }
        try await start()
    }

    /// 换旁白声音：先停渲染器，再写库（已就绪句标过时），再按新声音启动。
    /// 顺序不能反：旧渲染器只在启动时读一次书的声音，还在跑时会把过时句按旧声音从缓存标回就绪。
    func changeVoice(_ id: String) async throws -> Bool {
        await shutdown()
        let ok = await store.writeVoice(id)
        try await start()
        if ok { await store.refreshAfterStaleChange() }
        return ok
    }

    // MARK: - 排队

    func enqueueChapter(_ id: Int64) async { await blocking { try $0.enqueueChapter(chapterId: id) } }
    func enqueueVolume(_ id: Int64) async { await blocking { try $0.enqueueVolume(volumeId: id) } }
    /// “生成有声书”：全书朗读的章按顺序排队。
    func enqueueBook() async { await blocking { try $0.enqueueBook() } }

    func regenerate(_ segmentID: Int64) async {
        store.failureReasons[segmentID] = nil
        await blocking { try $0.regenerate(segmentId: segmentID) }
    }

    func focus(chapter: Int64?) { renderer?.focusChapter(chapterId: chapter) }

    func pause() {
        renderer?.pause()
        if renderer != nil { state = .paused }
    }

    func resume() {
        renderer?.resume()
        if renderer != nil { state = .running }
    }

    func cancelChapter(_ id: Int64) {
        renderer?.cancelChapter(chapterId: id)
        scheduleQueueRefresh()
    }

    func cancelAll() {
        renderer?.cancelAll()
        scheduleQueueRefresh()
    }

    private func blocking(_ call: @escaping @Sendable (Renderer) throws -> some Sendable) async {
        guard let r = renderer else { return }
        do {
            _ = try await Task.detached { try call(r) }.value
            if state != .paused { state = .running }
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
            switch event {
            case let .progress(q, r, f):
                queued = q
                ready = r
                failed = f
            case .idle:
                if state != .paused { state = .idle }
            case .engineUnavailable(let message):
                state = .engineUnavailable(message)
            case .segmentStarted:
                if state == .idle { state = .running }
            default:
                break
            }
        }
        scheduleQueueRefresh()
    }

    func scheduleQueueRefresh() {
        queueRefreshQueued = true
        guard !refreshingQueue else { return }
        refreshingQueue = true
        Task { await drainQueueRefresh() }
    }

    private func drainQueueRefresh() async {
        let project = store.project
        while queueRefreshQueued {
            queueRefreshQueued = false
            let task = Task.detached { try project.queue() }
            if let fresh = try? await task.value, fresh != queue {
                queue = fresh
                volumeSummaries = Self.group(fresh)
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
