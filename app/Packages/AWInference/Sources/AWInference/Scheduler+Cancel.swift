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
        guard var item = pending[id] else {
            if llmPending[id] != nil { cancelLlm(id) } else { rememberEarlyCancel(id) }
            return
        }
        guard let workerID = item.workerID else {
            queue.removeAll { $0 == id }
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        guard item.cancelDeadline == nil, let worker = workers[workerID] else { return }
        item.cancelDeadline = now() + cancelGrace
        pending[id] = item
        worker.handle.send(.cancel(id: id))
    }

    /// 取消宽限期已过：结束进程，请求回复 .cancelled。进程之后的 exited 不触发重试。
    func expireCancels(at instant: ContinuousClock.Instant) {
        let expired = pending.values
            .filter { item in item.cancelDeadline.map { $0 <= instant } ?? false }
            .map(\.request.id)
            .sorted()
        for id in expired {
            guard let item = pending.removeValue(forKey: id) else { continue }
            if let workerID = item.workerID, var worker = workers[workerID] {
                schedulerLog.notice("取消超时，结束工作进程 pid=\(worker.handle.pid) id=\(id, privacy: .public)")
                worker.requestID = nil
                workers[workerID] = worker
                stopWorker(workerID)
            }
            item.reply.resume(returning: .failure(Self.cancelledError))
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
