// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 取消

extension Scheduler {
    static let cancelledError = InferenceError(.cancelled, "请求已取消")

    /// 排队中：移出队列并回复 .cancelled。
    /// 执行中：给工作进程发 cancel，等它在 cancelGrace 内回复；超时由 tick 结束进程。
    /// 已完成、未知 id、已在等取消确认：忽略。
    func cancelRequest(_ id: String) {
        guard var item = pending[id] else { return }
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
