// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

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
        case .result(let id, var metadata):
            guard let worker = workers[workerID] else { return }
            // 换模或更新快照后，旧进程仍可能完成上一句，版本必须取自实际合成进程。
            metadata.modelRevision = worker.model.directory.lastPathComponent
            finish(id, on: workerID, with: .success(SynthesisOutput(pcm: payload, metadata: metadata)),
                   peakMemoryMB: metadata.workerPeakMemoryMB)
        case .failed(let id, let error):
            finish(id, on: workerID, with: .failure(error), peakMemoryMB: nil)
        }
    }

    /// 回复请求并让工作进程回到空闲。id 与进程当前请求不符时忽略（例如已因取消超时结束的请求）。
    /// 超时和压力暂停都要回收进程，等退出后再重排。
    private func finish(_ id: String, on workerID: Int, with result: Result<SynthesisOutput, InferenceError>,
                        peakMemoryMB: Int?) {
        guard var worker = workers[workerID], worker.requestID == id else {
            schedulerLog.notice("忽略不匹配的回复 id=\(id, privacy: .public)")
            return
        }
        if pending[id]?.interruption == .timedOut || pending[id]?.interruption == .suspended {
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
        let foreground = pending[id]?.request.foreground == true
        if case .success = result, !foreground, pending[id]?.interruption == nil { backoff.finishedBackground() }
        if let item = pending.removeValue(forKey: id) {
            item.reply.resume(returning: item.interruption == nil ? result : .failure(Self.cancelledError))
        }
        // 标了退役的做完这一句就结束。critical 期间后台句做完也让出内存，除非前台正等着用。
        let yields = pressureLevel == .critical && !foreground && !hasRunnable(worker.model)
        if retiring || yields { stopWorker(workerID) }
        dispatch()
    }
}
