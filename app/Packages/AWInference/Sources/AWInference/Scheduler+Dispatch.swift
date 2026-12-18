// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 派发

extension Scheduler {
    /// 从队首开始派给空闲的工作进程；最后按需启动新进程。
    /// 队首是显式请求且要别的模型时切过去；队首是非显式请求而当前处于显式切换状态时，回到 configure 的模型。
    func dispatch() {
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
        launchWorkersIfNeeded()
    }

    /// 队首（及紧随其后）要当前模型的请求还没有进程可用时，启动新进程，直到达到通道数。
    private func launchWorkersIfNeeded() {
        guard let current else { return }
        let model = current.info
        let waiting = queue.prefix { pending[$0]?.model.id == model.id }.count
        while activeWorkerCount < current.lanes && loadingWorkerCount(for: model.id) < waiting {
            guard launchWorker(model) else { return }
        }
    }

    /// 不含 stopping 的工作进程数（它们都占着内存）。
    var activeWorkerCount: Int {
        workers.values.filter { $0.state != .stopping }.count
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
        worker.requestID = requestID
        worker.idleSince = nil
        workers[workerID] = worker
        let r = item.request
        worker.handle.send(.synthesize(WorkerJob(id: r.id, text: r.text, voice: r.voice, language: r.language, seed: r.seed)))
    }

    /// 启动一个工作进程并发送 load。失败且该模型没有其他进程时，排队中要这个模型的请求都报 modelLoadFailed。
    private func launchWorker(_ model: ModelInfo) -> Bool {
        let handle: any WorkerHandle
        do {
            handle = try launcher.launch()
        } catch {
            schedulerLog.error("启动工作进程失败：\(String(describing: error), privacy: .public)")
            let hasOthers = workers.values.contains { $0.model.id == model.id && $0.state != .stopping }
            if !hasOthers {
                failQueued(where: { $0.model.id == model.id },
                           with: InferenceError(.modelLoadFailed, "无法启动工作进程：\(error)"))
            }
            return false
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
        workers[id] = Worker(id: id, handle: handle, model: model, state: .loading, requestID: nil,
                             idleSince: nil, peakMemoryMB: nil, eventTask: task)
        schedulerLog.info("启动工作进程 pid=\(handle.pid) 模型=\(model.id.rawValue, privacy: .public)")
        handle.send(.load(modelDir: model.directory.path, modelID: model.id))
        return true
    }

    // MARK: - 模型切换与停止

    /// 切换工作进程使用的模型；空闲进程立即结束，忙进程做完后结束（见 finish）。
    /// 回到 configure 的模型时恢复它的通道数和降级原因；显式模型的通道数按预算重算。
    private func switchModel(to model: ModelInfo) {
        if let configured, configured.info.id == model.id {
            current = configured
        } else {
            let limit = config?.memoryLimitMB ?? InferenceSettings.minimumMemoryLimitMB
            current = ResolvedModel(info: model, lanes: MemoryBudget.plan(limitMB: limit, requested: model.id).lanes)
        }
        schedulerLog.info("切换模型到 \(model.id.rawValue, privacy: .public)，通道数 \(self.current?.lanes ?? 0)")
        stopIdleWorkers(notMatching: model.id)
    }

    /// 结束不是指定模型的、未在合成的工作进程（idle 或 loading）。
    func stopIdleWorkers(notMatching id: ModelID) {
        let ids = workers.values
            .filter { $0.model.id != id && ($0.state == .idle || $0.state == .loading) }
            .map(\.id)
        for workerID in ids { stopWorker(workerID) }
    }

    /// 标为 stopping 并结束进程；记录在 .exited 到达时移除。
    func stopWorker(_ workerID: Int) {
        guard var worker = workers[workerID], worker.state != .stopping else { return }
        worker.state = .stopping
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
            worker.idleSince = now()
            workers[workerID] = worker
            dispatch()
        case .loadFailed(let reason):
            guard let worker = workers[workerID] else { return }
            schedulerLog.error("模型加载失败 pid=\(worker.handle.pid)：\(reason, privacy: .public)")
            stopWorker(workerID)
            failQueued(where: { $0.model.id == worker.model.id },
                       with: InferenceError(.modelLoadFailed, "模型 \(worker.model.id.rawValue) 加载失败：\(reason)"))
            dispatch()
        case .result(let id, let metadata):
            finish(id, on: workerID, with: .success(SynthesisOutput(pcm: payload, metadata: metadata)),
                   peakMemoryMB: metadata.workerPeakMemoryMB)
        case .failed(let id, let error):
            finish(id, on: workerID, with: .failure(error), peakMemoryMB: nil)
        }
    }

    /// 回复请求并让工作进程回到空闲。id 与进程当前请求不符时忽略（例如已取消的旧请求）。
    private func finish(_ id: String, on workerID: Int, with result: Result<SynthesisOutput, InferenceError>,
                        peakMemoryMB: Int?) {
        guard var worker = workers[workerID], worker.requestID == id else {
            schedulerLog.notice("忽略不匹配的回复 id=\(id, privacy: .public)")
            return
        }
        if let peakMemoryMB { worker.peakMemoryMB = peakMemoryMB }
        worker.requestID = nil
        if worker.state == .busy {
            worker.state = .idle
            worker.idleSince = now()
        }
        workers[workerID] = worker
        pending.removeValue(forKey: id)?.reply.resume(returning: result)
        // 模型已切换：旧模型的进程做完这一句就结束，让出通道。
        if worker.model.id != current?.info.id { stopWorker(workerID) }
        dispatch()
    }

    /// 进程退出：移除记录；正在处理的请求报 workerCrashed（崩溃重试由 Task 7 实现）。
    private func workerExited(_ workerID: Int, status: Int32) {
        guard let worker = workers.removeValue(forKey: workerID) else { return }
        if worker.state != .stopping {
            schedulerLog.error("工作进程异常退出 pid=\(worker.handle.pid) 状态=\(status)")
        }
        if let id = worker.requestID {
            pending.removeValue(forKey: id)?.reply.resume(
                returning: .failure(InferenceError(.workerCrashed, "工作进程异常退出（状态 \(status)）")))
        }
        dispatch()
    }
}
