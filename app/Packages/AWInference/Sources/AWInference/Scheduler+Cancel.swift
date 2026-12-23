// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 取消

extension Scheduler {
    static let cancelledError = InferenceError(.cancelled, "请求已取消")
    /// 先到的取消最多记这么多条，超出时丢最早的。
    static let earlyCancelLimit = 256
    /// 先到的取消保留这么久，由 tick 清理。
    static let earlyCancelTTL: Duration = .seconds(60)

    /// 排队中：移出队列并回复 .cancelled。
    /// 执行中：给工作进程发 cancel，等它在 cancelGrace 内回复；超时由 tick 结束进程。
    /// 未知 id（可能是 synthesize 还没进入调度者）：记下来，之后同一 id 的 submit 直接回 .cancelled。
    /// 已在等取消确认：忽略。
    func cancelRequest(_ id: String) {
        if let task = generationTasks[id] {
            task.cancel()
            return
        }
        guard var item = pending[id] else {
            rememberEarlyCancel(id)
            return
        }
        guard let workerID = item.workerID else {
            queue.removeAll { $0 == id }
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            dispatch()
            return
        }
        guard item.interruption != .cancelled, let worker = workers[workerID] else { return }
        let alreadyCancelling = item.interruption != nil
        item.interruption = .cancelled
        pending[id] = item
        // 用户取消优先于超时重试，不重复发送，也不延长宽限期。
        guard !alreadyCancelling else { return }
        workers[workerID]?.deadline = now() + cancelGrace
        worker.handle.send(.cancel(id: id))
    }

    /// 各通道独立计时。退役中仍在执行的进程也受截止时间约束。
    func expireWorkers(at instant: ContinuousClock.Instant) {
        for workerID in workers.keys.sorted() {
            guard let worker = workers[workerID], let deadline = worker.deadline, deadline <= instant else { continue }
            if worker.state == .loading {
                schedulerLog.error("模型加载超时，回收工作进程 pid=\(worker.handle.pid)")
                stopWorker(workerID)
                handleLoadFailure(worker.model.id, reason: "加载超时")
                continue
            }
            guard let id = worker.requestID, let item = pending[id] else { continue }
            if item.interruption == nil {
                let phase = worker.timing?.firstAudio == nil ? "首音频块" : "整句合成"
                schedulerLog.error("\(phase, privacy: .public)超时，取消当前请求 pid=\(worker.handle.pid)")
                pending[id]?.interruption = .timedOut
                // 超时不再重试：放宽这个模型、语言的估计，下一句不再按偏快的速度判超时
                speeds[worker.model.id, default: [:]][item.request.language, default: SynthesisTiming()]
                    .recordTimeout(at: instant)
                workers[workerID]?.deadline = instant + cancelGrace
                worker.handle.send(.cancel(id: id))
                if cancelGrace > .zero { continue }
            }
            schedulerLog.notice("取消超时，回收工作进程 pid=\(worker.handle.pid)")
            stopWorker(workerID)
        }
    }
}

// MARK: - 先到的取消

extension Scheduler {
    func rememberEarlyCancel(_ id: String) {
        guard !earlyCancels.contains(where: { $0.id == id }) else { return }
        earlyCancels.append((id: id, at: now()))
        if earlyCancels.count > Self.earlyCancelLimit {
            earlyCancels.removeFirst(earlyCancels.count - Self.earlyCancelLimit)
        }
    }

    /// 有记着的先到取消就删掉并返回 true。
    func takeEarlyCancel(_ id: String) -> Bool {
        guard let index = earlyCancels.firstIndex(where: { $0.id == id }) else { return false }
        earlyCancels.remove(at: index)
        return true
    }

    func expireEarlyCancels(at instant: ContinuousClock.Instant) {
        earlyCancels.removeAll { $0.at + Self.earlyCancelTTL <= instant }
    }
}
