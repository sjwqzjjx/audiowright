// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 派发

extension Scheduler {
    /// 换模型要先腾内存时，最多让这么多句别的模型的后台请求先做完，再换过去。
    static let maxBypass = 8
    /// 别的模型空闲这么久后，才为多开一条通道把它卸掉，避免来回换。
    static let scaleUpLinger: Duration = .seconds(30)

    /// 派给空闲的工作进程；再按需腾内存、启动新进程。
    /// 启动失败让排队请求失败后，队首可能变成别的模型，所以再走一遍；每轮至少移走一个请求，不会无限循环。
    func dispatch() {
        repeat {
            assignQueued()
        } while launchWorkersIfNeeded()
    }

    /// 压力期只看前台队列，后台队首不能触发换模或补位。
    func runnable(_ item: Pending) -> Bool {
        pressureUntil == nil || item.request.foreground
    }

    func hasRunnable(_ model: ModelInfo) -> Bool { runnableCount(model) > 0 }

    private func runnableCount(_ model: ModelInfo) -> Int {
        queue.filter { id in pending[id].map { runnable($0) && $0.model.info == model } ?? false }.count
    }

    private var head: Pending? { queue.first.flatMap { pending[$0] }.flatMap { runnable($0) ? $0 : nil } }

    private var busyCount: Int { workers.values.filter { $0.requestID != nil }.count }

    private func live(_ model: ModelInfo) -> [Worker] {
        workers.values.filter { $0.model == model && $0.state != .stopping }.sorted { $0.id < $1.id }
    }

    /// 结束中的进程算作即将归还；要新的内存只能从还活着的进程里腾。
    private var projectedFreeMB: Int {
        synthesisLimitMB - workers.values.filter { $0.state != .stopping }
            .reduce(0) { $0 + MemoryBudget.estimatedPeakMB($1.model.id) }
    }

    /// 这个模型没有活着的进程，且不结束别的进程就起不来。
    private func needsEviction(_ model: ModelInfo) -> Bool {
        live(model).isEmpty && (MemoryBudget.estimatedPeakMB(model.id) > projectedFreeMB
            || workers.values.filter { $0.state != .stopping }.count >= processLimit)
    }

    private func assignQueued() {
        while busyCount < laneLimit, let (id, workerID) = nextAssignment() {
            assign(id, to: workerID)
        }
    }

    /// 队首优先。队首在等加载或腾内存时，后面的请求可以先用别的模型的空闲进程：
    /// - 队首是前台句：只有不占用它的通道、不拖延换模型时才让。
    /// - 队首是后台句且要腾内存：同模型的句子连着做，最多越过它 `maxBypass` 句。
    private func nextAssignment() -> (String, Int)? {
        guard let first = queue.first, let head else { return nil }
        if let worker = idleWorker(for: head.model.info) { return (first, worker) }
        let blocked = needsEviction(head.model.info)
        if head.request.foreground, blocked || busyCount + 1 >= laneLimit { return nil }
        if blocked, head.bypassed >= Self.maxBypass { return nil }
        for id in queue.dropFirst() {
            guard let item = pending[id], runnable(item), let worker = idleWorker(for: item.model.info) else { continue }
            if blocked { pending[first]?.bypassed += 1 }
            return (id, worker)
        }
        return nil
    }

    /// 只有退出事件能归还预算，所以腾内存后要等进程真正退出，下一轮才会启动。
    private func launchWorkersIfNeeded() -> Bool {
        stopSurplusLoading()
        guard let head else { return false }
        current = head.model
        var seen: [ModelInfo] = []
        for id in queue {
            guard let item = pending[id], runnable(item), !seen.contains(item.model.info) else { continue }
            let isHead = seen.isEmpty
            seen.append(item.model.info)
            if isHead { makeRoom(for: head) }
            if case .failed(failedQueued: true) = launch(item.model) { return true }
            // 队首还在等别的进程退出：腾出来的内存留给它，不能被后面的模型占走。
            if isHead, live(item.model.info).isEmpty { break }
        }
        reclaimGenerationForForeground(head)
        return false
    }

    /// 取消、压力或换模后回收失去需求的加载进程。
    private func stopSurplusLoading() {
        var kept: [ModelID: Int] = [:]
        for worker in workers.values.filter({ $0.state == .loading }).sorted(by: { $0.id < $1.id }) {
            if kept[worker.model.id, default: 0] < runnableCount(worker.model) {
                kept[worker.model.id, default: 0] += 1
            } else {
                stopWorker(worker.id)
            }
        }
    }

    private func launch(_ target: ResolvedModel) -> LaunchOutcome {
        let model = target.info, peak = MemoryBudget.estimatedPeakMB(model.id)
        while true {
            let same = live(model)
            let loading = same.filter { $0.state == .loading }
            // 结束中的进程真正退出前仍占通道（生产者可能还在用 GPU）。
            let occupied = workers.values.filter { $0.model == model }.count
            let active = workers.values.filter { $0.state != .idle }.count
            guard laneLimit > 0, loading.count < runnableCount(model), !loading.contains(where: { $0.waitingForLoadRecovery }),
                  occupied < min(target.lanes, laneLimit), same.isEmpty || active < laneLimit,
                  workers.values.filter({ $0.state != .stopping }).count < processLimit,
                  fitsMemoryBudget(peak) else { return .settled }
            if case .failed(let failedQueued) = launchWorker(model) { return .failed(failedQueued: failedQueued) }
        }
    }

    /// 为队首腾内存，只结束必要的数量。
    private func makeRoom(for head: Pending) {
        let model = head.model.info, peak = MemoryBudget.estimatedPeakMB(model.id)
        if live(model).isEmpty {
            guard !groupsBefore(head) else { return }
            while needsEviction(model) {
                let others = workers.values.filter { $0.state != .stopping }
                guard let victim = evictionOrder(others).first else { break }
                schedulerLog.info("为 \(model.id.rawValue, privacy: .public) 腾内存，结束 pid=\(victim.handle.pid)")
                retire(victim.id)
            }
            if head.request.foreground, pressureLevel == .critical, !fitsMemoryBudget(peak) {
                suspendBackgroundForForeground()
            }
        } else if peak > projectedFreeMB, live(model).count < min(head.model.lanes, laneLimit),
                  live(model).allSatisfy({ $0.state == .busy }) {
            // 只是多开一条通道：长时间没用的其他模型才让位。
            let stale = workers.values.filter { worker in
                worker.state == .idle && worker.model != model && !hasRunnable(worker.model)
                    && (worker.idleSince.map { now() - $0 >= Self.scaleUpLinger } ?? false)
            }
            if let victim = stale.min(by: { $0.id < $1.id }) { retire(victim.id) }
        }
    }

    /// 放不下两个模型时先把手上模型的后台句做一批。没有同模型的句子、到了上限或队首是前台就不等。
    private func groupsBefore(_ head: Pending) -> Bool {
        guard !head.request.foreground, head.bypassed < Self.maxBypass, needsEviction(head.model.info) else { return false }
        return queue.contains { id in
            guard let item = pending[id], runnable(item), item.model.info != head.model.info else { return false }
            return !live(item.model.info).isEmpty
        }
    }

    /// 先结束闲得最久的，再是加载中的，最后才等忙的做完。
    private func evictionOrder(_ list: [Worker]) -> [Worker] {
        let idle = list.filter { $0.state == .idle }
        if let oldest = idle.min(by: { ($0.idleSince ?? now()) < ($1.idleSince ?? now()) }) { return [oldest] }
        return retirementOrder(list)
    }

    /// 可选生成恰好挡住了前台需要的通道或内存时，请它停下。
    private func reclaimGenerationForForeground(_ head: Pending) {
        guard !reservations.isEmpty else { return }
        let model = head.model.info
        let waiting = queue.filter { id in
            pending[id].map { $0.request.foreground && $0.model.info == model } ?? false
        }.count
        let loading = live(model).filter { $0.state == .loading }.count
        if waiting > loading, live(model).count < head.model.lanes { stopAuxiliaryGeneration() }
    }

    private func idleWorker(for model: ModelInfo) -> Int? {
        workers.values.filter { $0.model == model && $0.state == .idle }.min { $0.id < $1.id }?.id
    }

    private func assign(_ requestID: String, to workerID: Int) {
        guard var worker = workers[workerID], var item = pending[requestID] else { return }
        queue.removeAll { $0 == requestID }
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
        worker.handle.send(.synthesize(WorkerJob(request: item.request)))
    }

    private enum LaunchOutcome { case settled, failed(failedQueued: Bool) }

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
            failQueued(where: { $0.model.info.id == model.id },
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
        return .settled
    }

    // MARK: - 退役与停止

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
