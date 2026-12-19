// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 本机 LLM：一条队列、最多一个工作进程
//
// 内存预算里 LLM 与 TTS 一起算。放不下时两类进程不同时驻留：
// 按到达顺序（seq）决定轮到谁——轮到 LLM 时 TTS 停止派发新句子、全部退役（空闲的立即结束，忙的做完再结束），
// 等它们退出后才启动 LLM；轮到 TTS 而 TTS 一个进程都没有时，结束空闲的 LLM 进程（忙则等它做完）。

extension Scheduler {
    typealias LlmReply = CheckedContinuation<Result<LlmOutput, InferenceError>, Never>

    struct LlmWorker {
        let id: Int
        let handle: any WorkerHandle
        let model: LlmModelInfo
        var state: WorkerStatus.State
        var killed = false
        var requestID: String?
        var idleSince: ContinuousClock.Instant?
        var peakMemoryMB: Int?
        var eventTask: Task<Void, Never>?
    }

    struct LlmPending {
        let request: LlmRequest
        var model: LlmModelInfo
        let explicit: Bool
        let reply: LlmReply
        var attempts = 0
        var running = false
        var cancelDeadline: ContinuousClock.Instant?
        let seq: Int
    }

    static let llmWorkerMissingMessage = "推理服务包内缺少 aw-llm-worker"

    func takeSeq() -> Int {
        defer { nextSeq += 1 }
        return nextSeq
    }

    // MARK: - 配置与提交

    /// configure 时按内存上限选 LLM 模型。失败只影响 LLM 请求，不影响 TTS。
    func configureLlm(_ config: ServiceConfig) {
        let previous = llmConfigured?.info.id
        do throws(InferenceError) {
            llmConfigured = try catalog(URL(fileURLWithPath: config.modelsRoot)).resolveLlm(limitMB: config.memoryLimitMB)
            llmConfigError = nil
        } catch {
            schedulerLog.notice("没有可用的本机 LLM 模型：\(error.message, privacy: .public)")
            llmConfigured = nil
            llmConfigError = error
        }
        guard let resolved = llmConfigured, previous != resolved.info.id else { return }
        for id in llmQueue {
            guard var item = llmPending[id], !item.explicit else { continue }
            item.model = resolved.info
            llmPending[id] = item
        }
    }

    func submitLlmRequest(_ raw: LlmRequest) async -> Result<LlmOutput, InferenceError> {
        if takeEarlyCancel(raw.id) { return .failure(Self.cancelledError) }
        let prepared: (request: LlmRequest, model: LlmModelInfo)
        switch prepareLlm(raw) {
        case .failure(let error): return .failure(error)
        case .success(let value): prepared = value
        }
        return await withCheckedContinuation { reply in
            llmPending[prepared.request.id] = LlmPending(request: prepared.request, model: prepared.model,
                                                         explicit: prepared.request.model != nil, reply: reply,
                                                         seq: takeSeq())
            llmQueue.append(prepared.request.id)
            dispatch()
        }
    }

    private func prepareLlm(_ raw: LlmRequest) -> Result<(request: LlmRequest, model: LlmModelInfo), InferenceError> {
        guard let config else { return .failure(InferenceError(.invalidRequest, "尚未 configure")) }
        guard llmLauncher != nil else { return .failure(InferenceError(.serviceUnavailable, Self.llmWorkerMissingMessage)) }
        let request: LlmRequest
        do throws(InferenceError) {
            request = try raw.validated()
        } catch {
            return .failure(error)
        }
        guard pending[request.id] == nil, llmPending[request.id] == nil else {
            return .failure(InferenceError(.invalidRequest, "请求 id 重复：\(request.id)"))
        }
        if let wanted = request.model {
            guard let found = catalog(URL(fileURLWithPath: config.modelsRoot)).findLlm(wanted) else {
                return .failure(InferenceError(.modelNotFound, "找不到本机 LLM 模型 \(wanted.rawValue)（目录：\(config.modelsRoot)）"))
            }
            return .success((request, found))
        }
        // 上次没找到（例如外置盘还没挂载）：再找一次
        if llmConfigured == nil { configureLlm(config) }
        guard let resolved = llmConfigured else {
            return .failure(llmConfigError ?? InferenceError(.modelNotFound, "找不到本机 LLM 模型"))
        }
        return .success((request, resolved.info))
    }

    // MARK: - 轮次与预算

    var ttsHeadSeq: Int? { queue.first.flatMap { pending[$0]?.seq } }
    var llmHeadSeq: Int? { llmQueue.first.flatMap { llmPending[$0]?.seq } }

    /// LLM 队首比 TTS 队首先到（或 TTS 队列为空）。
    var llmHasTurn: Bool {
        guard let llm = llmHeadSeq else { return false }
        return llm < (ttsHeadSeq ?? .max)
    }

    var ttsHasTurn: Bool {
        guard let tts = ttsHeadSeq else { return false }
        return tts < (llmHeadSeq ?? .max)
    }

    /// 所有尚未退出的 TTS 进程（含 stopping）的估算峰值之和。
    var ttsAliveMB: Int { workers.values.reduce(0) { $0 + MemoryBudget.estimatedPeakMB($1.model.id) } }

    var llmAliveMB: Int { llmWorker.map { MemoryBudget.estimatedPeakMB($0.model.id) } ?? 0 }

    /// 轮到 LLM、还没有 LLM 进程、且与现存 TTS 进程放不下：TTS 必须让路。
    var llmNeedsRoom: Bool {
        guard llmHasTurn, llmWorker == nil, let head = llmQueue.first, let item = llmPending[head] else { return false }
        return !llmFits(item.model.id)
    }

    private func llmFits(_ id: LlmModelID) -> Bool {
        workers.isEmpty || ttsAliveMB + MemoryBudget.estimatedPeakMB(id) <= memoryLimitMB
    }

    // MARK: - 派发

    /// 让 TTS 给 LLM 腾地方：全部退役，空闲和加载中的立即结束，忙的做完这一句再结束。
    func makeRoomForLlm() {
        guard llmNeedsRoom else { return }
        let alive = workers.values.filter { $0.state != .stopping }.count
        if alive > 0 { schedulerLog.info("预算不足，卸载 \(alive) 个 TTS 工作进程以加载 LLM") }
        retireWorkers { _ in true }
    }

    func dispatchLlm() {
        guard let head = llmQueue.first, let item = llmPending[head] else { return }
        if let worker = llmWorker {
            guard worker.state != .stopping else { return }  // 等它退出
            if worker.model.id != item.model.id {
                if worker.requestID == nil { stopLlmWorker() }
                return
            }
            if worker.state == .idle { assignLlm(head) }
            return
        }
        guard llmFits(item.model.id) else {
            makeRoomForLlm()
            return
        }
        launchLlmWorker(item.model)
    }

    /// 轮到 TTS、TTS 一个可用进程都没有、而 LLM 进程占着放不下的内存：结束空闲的 LLM 进程。
    /// 返回 true 表示 TTS 应等待（LLM 正忙或正在退出）。
    func evictLlmForTts(_ id: ModelID) -> Bool {
        guard let worker = llmWorker, ttsHasTurn, activeWorkerCount == 0 else { return false }
        guard ttsAliveMB + llmAliveMB + MemoryBudget.estimatedPeakMB(id) > memoryLimitMB else { return false }
        if worker.requestID == nil, worker.state != .stopping {
            schedulerLog.info("预算不足，卸载空闲的 LLM 工作进程以启动 TTS")
            stopLlmWorker()
        }
        return true
    }

    private func assignLlm(_ id: String) {
        guard var worker = llmWorker, var item = llmPending[id] else { return }
        llmQueue.removeFirst()
        item.running = true
        llmPending[id] = item
        worker.state = .busy
        worker.requestID = id
        worker.idleSince = nil
        llmWorker = worker
        let r = item.request
        worker.handle.send(.complete(LlmJob(id: r.id, system: r.system, user: r.user, schemaJSON: r.schemaJSON,
                                            maxTokens: r.maxTokens, temperature: r.temperature, seed: r.seed)))
    }

    private func launchLlmWorker(_ model: LlmModelInfo) {
        guard let llmLauncher else {
            failQueuedLlm(where: { _ in true }, with: InferenceError(.serviceUnavailable, Self.llmWorkerMissingMessage))
            return
        }
        let handle: any WorkerHandle
        do {
            handle = try llmLauncher.launch()
        } catch {
            schedulerLog.error("启动 LLM 工作进程失败：\(String(describing: error), privacy: .public)")
            failQueuedLlm(where: { $0.model.id == model.id },
                          with: InferenceError(.modelLoadFailed, "无法启动 LLM 工作进程：\(error)"))
            return
        }
        let id = nextWorkerID
        nextWorkerID += 1
        let events = handle.events
        let task = Task { [weak self] in
            for await event in events {
                guard let self else { return }
                await self.handleLlm(event, workerID: id)
            }
        }
        llmWorker = LlmWorker(id: id, handle: handle, model: model, state: .loading, eventTask: task)
        schedulerLog.info("启动 LLM 工作进程 pid=\(handle.pid) 模型=\(model.id.rawValue, privacy: .public)")
        handle.send(.loadLlm(modelDir: model.directory.path, modelID: model.id))
    }

    /// 标为 stopping 并结束进程（只发一次 terminate）；记录在 .exited 到达时移除。
    func stopLlmWorker() {
        guard var worker = llmWorker, !worker.killed else { return }
        worker.state = .stopping
        worker.killed = true
        llmWorker = worker
        worker.handle.terminate()
    }

    func failQueuedLlm(where match: (LlmPending) -> Bool, with error: InferenceError) {
        let failing = llmQueue.filter { llmPending[$0].map(match) ?? false }
        llmQueue.removeAll { failing.contains($0) }
        for id in failing {
            llmPending.removeValue(forKey: id)?.reply.resume(returning: .failure(error))
        }
    }

    // MARK: - 事件

    func handleLlm(_ event: WorkerEvent, workerID: Int) {
        guard let worker = llmWorker, worker.id == workerID else { return }
        switch event {
        case .message(.ready, _):
            guard worker.state == .loading else { return }
            llmWorker?.state = .idle
            llmWorker?.idleSince = now()
            dispatch()
        case .message(.loadFailed(let reason), _):
            schedulerLog.error("LLM 模型加载失败 pid=\(worker.handle.pid)：\(reason, privacy: .public)")
            stopLlmWorker()
            failQueuedLlm(where: { $0.model.id == worker.model.id },
                          with: InferenceError(.modelLoadFailed, "模型 \(worker.model.id.rawValue) 加载失败：\(reason)"))
            dispatch()
        case .message(.completed(let id, let metadata), let payload):
            let text = String(decoding: payload, as: UTF8.self)
            finishLlm(id, with: .success(LlmOutput(text: text, metadata: metadata)), peakMemoryMB: metadata.workerPeakMemoryMB)
        case .message(.failed(let id, let error), _):
            finishLlm(id, with: .failure(error), peakMemoryMB: nil)
        case .message(.result(let id, _), _):
            schedulerLog.fault("LLM 工作进程发来合成结果，忽略 id=\(id, privacy: .public)")
        case .exited(let status):
            llmWorkerExited(status: status)
        }
    }

    private func finishLlm(_ id: String, with result: Result<LlmOutput, InferenceError>, peakMemoryMB: Int?) {
        guard var worker = llmWorker, worker.requestID == id else {
            schedulerLog.notice("忽略不匹配的 LLM 回复 id=\(id, privacy: .public)")
            return
        }
        if let peakMemoryMB { worker.peakMemoryMB = peakMemoryMB }
        worker.requestID = nil
        let retiring = worker.state == .stopping
        if !retiring {
            worker.state = .idle
            worker.idleSince = now()
        }
        llmWorker = worker
        if let item = llmPending.removeValue(forKey: id) {
            item.reply.resume(returning: item.cancelDeadline == nil ? result : .failure(Self.cancelledError))
        }
        if retiring { stopLlmWorker() }
        dispatch()
    }

    /// 进程退出：调度者主动结束的不处理；加载中退出让排队请求失败；执行中退出放回队首重试一次。
    private func llmWorkerExited(status: Int32) {
        guard let worker = llmWorker else { return }
        llmWorker = nil
        if !worker.killed {
            schedulerLog.error("LLM 工作进程异常退出 pid=\(worker.handle.pid) 状态=\(status)")
            if worker.state == .loading {
                failQueuedLlm(where: { $0.model.id == worker.model.id },
                              with: InferenceError(.modelLoadFailed,
                                                   "模型 \(worker.model.id.rawValue) 加载时工作进程退出（状态 \(status)）"))
            } else if let id = worker.requestID {
                requeueLlmAfterCrash(id, status: status)
            }
        }
        dispatch()
    }

    private func requeueLlmAfterCrash(_ id: String, status: Int32) {
        guard var item = llmPending[id] else { return }
        if item.cancelDeadline != nil {
            llmPending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        item.attempts += 1
        if item.attempts >= Self.maxCrashAttempts {
            llmPending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(
                InferenceError(.workerCrashed, "LLM 工作进程两次异常退出（最后状态 \(status)）")))
            return
        }
        item.running = false
        llmPending[id] = item
        llmQueue.insert(id, at: 0)
    }

    // MARK: - 取消、回收、压力

    /// 排队中直接回 cancelled；执行中给进程发 cancel，cancelGrace 内没回复由 tick 结束进程。
    func cancelLlm(_ id: String) {
        guard var item = llmPending[id] else { return }
        guard item.running else {
            llmQueue.removeAll { $0 == id }
            llmPending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        guard item.cancelDeadline == nil, let worker = llmWorker else { return }
        item.cancelDeadline = now() + cancelGrace
        llmPending[id] = item
        worker.handle.send(.cancel(id: id))
    }

    func expireLlmCancels(at instant: ContinuousClock.Instant) {
        let expired = llmPending.values
            .filter { item in item.cancelDeadline.map { $0 <= instant } ?? false }
            .map(\.request.id)
            .sorted()
        for id in expired {
            guard let item = llmPending.removeValue(forKey: id) else { continue }
            if var worker = llmWorker, worker.requestID == id {
                schedulerLog.notice("LLM 取消超时，结束工作进程 pid=\(worker.handle.pid)")
                worker.requestID = nil
                llmWorker = worker
                stopLlmWorker()
            }
            item.reply.resume(returning: .failure(Self.cancelledError))
        }
    }

    /// 空闲超过 idleTimeout 或内存压力时结束空闲的 LLM 进程。
    func stopIdleLlm(olderThan instant: ContinuousClock.Instant?) {
        guard let worker = llmWorker, worker.state == .idle else { return }
        if let instant {
            guard let since = worker.idleSince, since + idleTimeout <= instant else { return }
        }
        stopLlmWorker()
    }
}
