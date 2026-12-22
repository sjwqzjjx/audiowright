// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 派发

extension Scheduler {
    /// 从队首开始派给空闲的工作进程；最后按需启动新进程。
    /// 启动失败让排队请求失败后，队首可能变成别的模型，所以再走一遍；每轮至少移走一个请求，不会无限循环。
    func dispatch() {
        repeat {
            assignQueued()
        } while launchWorkersIfNeeded()
    }

    /// 队首是显式请求且要别的模型时切过去；队首是非显式请求而当前处于显式切换状态时，回到 configure 的模型。
    private func assignQueued() {
        while let head = queue.first, let item = pending[head], let current {
            if item.model.id != current.info.id {
                guard item.explicit || item.model.id == configured?.info.id else {
                    // 不应出现：非显式请求在 configure 换模型时已改绑。
                    schedulerLog.fault("非显式请求的模型与 configure 结果不符 id=\(head, privacy: .public)")
                    failQueued(where: { $0.request.id == head },
                               with: InferenceError(.modelNotFound, "请求的目标模型已失效"))
                    continue
                }
                switchModel(to: item.model)
                continue
            }
            guard let workerID = idleWorker(for: current.info.id) else { break }
            assign(head, to: workerID)
        }
    }

    /// 队首（及紧随其后）要当前模型的请求还没有进程可用时，启动新进程，直到达到有效通道数。
    /// 返回 true 表示启动失败并让排队请求失败了，需要重新派发。
    private func launchWorkersIfNeeded() -> Bool {
        guard let current else { return false }
        let model = current.info
        let waiting = queue.prefix { pending[$0]?.model.id == model.id }.count
        guard !workers.values.contains(where: { $0.state == .loading && $0.waitingForLoadRecovery }) else { return false }
        // terminate 只是发出信号，直到 exited 才能补位。
        while workers.count < effectiveLanes && loadingWorkerCount(for: model.id) < waiting
                && fitsMemoryBudget(model.id) {
            switch launchWorker(model) {
            case .launched: continue
            case .failed(let failedQueued): return failedQueued
            }
        }
        return false
    }

    /// 再启动一个 id 模型的进程后，所有尚未退出的进程（含 stopping）的估算峰值之和不超过内存上限。
    /// 切换模型时也要计入正在退出的进程。
    /// 没有任何进程时总允许启动一个，避免显式指定超出预算的模型时永远挂起。
    private func fitsMemoryBudget(_ id: ModelID) -> Bool {
        guard !workers.isEmpty else { return true }
        let alive = workers.values.reduce(0) { $0 + MemoryBudget.estimatedPeakMB($1.model.id) }
        return alive + MemoryBudget.estimatedPeakMB(id) <= memoryLimitMB
    }

    /// configure 的内存上限（取下限 4096 后）。
    var maxLanes: Int { config?.maxLanes ?? MemoryBudget.defaultMaxLanes }

    var memoryLimitMB: Int {
        max(config?.memoryLimitMB ?? 0, InferenceSettings.minimumMemoryLimitMB)
    }

    /// 有效通道数：当前模型的通道数，critical 压力期内不超过 1。
    var effectiveLanes: Int {
        let lanes = current?.lanes ?? 0
        return pressureUntil == nil ? lanes : min(lanes, 1)
    }

    private func loadingWorkerCount(for id: ModelID) -> Int {
        workers.values.filter { $0.model.id == id && $0.state == .loading }.count
    }

    private func idleWorker(for id: ModelID) -> Int? {
        workers.values
            .filter { $0.model.id == id && $0.state == .idle }
            .min { $0.id < $1.id }?.id
    }

    private func assign(_ requestID: String, to workerID: Int) {
        guard var worker = workers[workerID], var item = pending[requestID] else { return }
        queue.removeFirst()
        item.workerID = workerID
        pending[requestID] = item
        worker.state = .busy
        let history = speeds[worker.model.id]?[item.request.language] ?? SynthesisTiming()
        // 各通道共用同一块 GPU：按当前忙碌通道数（含这一句）放宽期限
        let busy = workers.values.filter { $0.state == .busy && $0.id != workerID }.count + 1
        let attempt = history.attempt(at: now(), length: item.request.text.count,
                                      firstLimit: firstAudioTimeout, limit: synthesisTimeout, busyLanes: busy)
        worker.timing = attempt
        worker.deadline = attempt.firstDeadline
        worker.requestID = requestID
        worker.idleSince = nil
        workers[workerID] = worker
        let r = item.request
        worker.handle.send(.synthesize(WorkerJob(id: r.id, text: r.text, voice: r.voice, language: r.language, seed: r.seed,
                                                 instruct: r.instruct)))
    }

    private enum LaunchOutcome { case launched, failed(failedQueued: Bool) }

    /// 启动一个工作进程并发送 load。失败且该模型没有其他进程时，排队中要这个模型的请求都报 modelLoadFailed。
    private func launchWorker(_ model: ModelInfo) -> LaunchOutcome {
        let handle: any WorkerHandle
        do {
            handle = try launcher.launch()
        } catch {
            schedulerLog.error("启动工作进程失败：\(String(describing: error), privacy: .public)")
            let hasOthers = workers.values.contains { $0.model.id == model.id && $0.state != .stopping }
            guard !hasOthers else { return .failed(failedQueued: false) }
            let before = queue.count
            failQueued(where: { $0.model.id == model.id },
                       with: InferenceError(.modelLoadFailed, "无法启动工作进程：\(error)"))
            return .failed(failedQueued: queue.count < before)
        }
        let id = nextWorkerID
        nextWorkerID += 1
        let events = handle.events
        // 事件任务只弱引用调度者，避免形成环；工作进程移除或调度者释放时取消。
        let task = Task { [weak self] in
            for await event in events {
                guard let self else { return }
                await self.handle(event, workerID: id)
            }
        }
        workers[id] = Worker(id: id, handle: handle, model: model, state: .loading,
                             deadline: now() + loadTimeout, eventTask: task)
        schedulerLog.info("启动工作进程 pid=\(handle.pid) 模型=\(model.id.rawValue, privacy: .public)")
        handle.send(.load(modelDir: model.directory.path, modelID: model.id))
        return .launched
    }

    // MARK: - 模型切换与停止

    /// 切换工作进程使用的模型；空闲和加载中的进程立即结束，忙进程做完后结束（见 finish）。
    /// 回到 configure 的模型时恢复它的通道数和降级原因；显式模型的通道数按预算重算。
    private func switchModel(to model: ModelInfo) {
        if let configured, configured.info.id == model.id {
            current = configured
        } else {
            current = ResolvedModel(info: model,
                                    lanes: MemoryBudget.plan(limitMB: memoryLimitMB, requested: model.id, maxLanes: maxLanes).lanes)
        }
        schedulerLog.info("切换模型到 \(model.id.rawValue, privacy: .public)，通道数 \(self.current?.lanes ?? 0)")
        retireWorkers { $0.model.id != model.id }
        enforceLaneLimit()
    }

    /// 让满足条件的进程退役：没在合成的立即结束，正在合成的标为 stopping、做完再结束。
    func retireWorkers(where match: (Worker) -> Bool) {
        let ids = workers.values.filter { $0.state != .stopping && match($0) }.map(\.id).sorted()
        for workerID in ids { retire(workerID) }
    }

    func retire(_ workerID: Int) {
        guard var worker = workers[workerID] else { return }
        if worker.requestID == nil {
            stopWorker(workerID)
        } else if worker.state != .stopping {
            worker.state = .stopping
            workers[workerID] = worker
        }
    }

    /// 标为 stopping 并结束进程（只发一次 terminate）；记录在 .exited 到达时移除。
    func stopWorker(_ workerID: Int) {
        guard var worker = workers[workerID], !worker.killed else { return }
        worker.state = .stopping
        worker.killed = true
        worker.deadline = nil
        workers[workerID] = worker
        worker.handle.terminate()
    }

    /// 让排队中满足条件的请求失败并移出队列。
    func failQueued(where match: (Pending) -> Bool, with error: InferenceError) {
        let failing = queue.filter { pending[$0].map(match) ?? false }
        queue.removeAll { failing.contains($0) }
        for id in failing {
            pending.removeValue(forKey: id)?.reply.resume(returning: .failure(error))
        }
    }
}

// MARK: - 事件处理

extension Scheduler {
    func handle(_ event: WorkerEvent, workerID: Int) {
        guard workers[workerID] != nil else { return }
        switch event {
        case .message(let message, let payload):
            // 每秒一次的 tick 之间也可能过期，迟到的首块或结果不能挽救已超时的请求。
            let instant = now()
            if let deadline = workers[workerID]?.deadline, deadline <= instant {
                expireWorkers(at: instant)
            }
            guard workers[workerID]?.killed == false else { return }
            handle(message, payload: payload, workerID: workerID)
        case .exited(let status):
            workerExited(workerID, status: status)
        }
    }

    private func handle(_ message: WorkerToScheduler, payload: Data, workerID: Int) {
        switch message {
        case .ready:
            guard var worker = workers[workerID], worker.state == .loading else { return }
            worker.state = .idle
            worker.deadline = nil
            worker.idleSince = now()
            workers[workerID] = worker
            dispatch()
        case .loadFailed(let reason):
            guard let worker = workers[workerID], worker.state == .loading else { return }
            schedulerLog.error("模型加载失败 pid=\(worker.handle.pid)：\(reason, privacy: .public)")
            stopWorker(workerID)
            handleLoadFailure(worker.model.id, reason: "加载失败：\(reason)")
            dispatch()
        case .transcript:
            return
        case .firstAudio(let id):
            guard var worker = workers[workerID], worker.requestID == id,
                  pending[id]?.interruption == nil, var timing = worker.timing,
                  timing.firstAudio == nil else { return }
            timing.firstAudio = now()
            worker.timing = timing
            worker.deadline = timing.endDeadline
            workers[workerID] = worker
        case .result(let id, let metadata):
            finish(id, on: workerID, with: .success(SynthesisOutput(pcm: payload, metadata: metadata)),
                   peakMemoryMB: metadata.workerPeakMemoryMB)
        case .failed(let id, let error):
            finish(id, on: workerID, with: .failure(error), peakMemoryMB: nil)
        }
    }

    /// 回复请求并让工作进程回到空闲。id 与进程当前请求不符时忽略（例如已因取消超时结束的请求）。
    /// 执行超时的进程即使在宽限期内回复也要回收，等退出后再重试。
    private func finish(_ id: String, on workerID: Int, with result: Result<SynthesisOutput, InferenceError>,
                        peakMemoryMB: Int?) {
        guard var worker = workers[workerID], worker.requestID == id else {
            schedulerLog.notice("忽略不匹配的回复 id=\(id, privacy: .public)")
            return
        }
        if pending[id]?.interruption == .timedOut {
            stopWorker(workerID)
            return
        }
        if let peakMemoryMB { worker.peakMemoryMB = peakMemoryMB }
        if case .success = result, let item = pending[id], item.interruption == nil, let timing = worker.timing {
            speeds[worker.model.id, default: [:]][item.request.language, default: SynthesisTiming()]
                .record(timing, length: item.request.text.count, end: now())
        }
        worker.timing = nil
        worker.requestID = nil
        worker.deadline = nil
        let retiring = worker.state == .stopping
        if !retiring {
            worker.state = .idle
            worker.idleSince = now()
        }
        workers[workerID] = worker
        if let item = pending.removeValue(forKey: id) {
            item.reply.resume(returning: item.interruption == nil ? result : .failure(Self.cancelledError))
        }
        // 标了退役，或模型已切换：做完这一句就结束，让出通道。
        if retiring || worker.model.id != current?.info.id { stopWorker(workerID) }
        dispatch()
    }
}
