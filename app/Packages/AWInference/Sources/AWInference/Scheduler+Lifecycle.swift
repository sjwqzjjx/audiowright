// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 工作进程退出与崩溃重试

extension Scheduler {
    /// 同一请求碰上崩溃的次数达到这个值就报 workerCrashed（即只重试一次）。
    static let maxCrashAttempts = 2

    /// 进程退出：移除记录。调度者主动结束的不做处理；
    /// 加载中退出按 loadFailed 处理（不重试、不自动重启）；执行中退出则把请求放回队首重试一次。
    func workerExited(_ workerID: Int, status: Int32) {
        guard let worker = workers.removeValue(forKey: workerID) else { return }
        if !worker.killed {
            schedulerLog.error("工作进程异常退出 pid=\(worker.handle.pid) 状态=\(status)")
            if worker.state == .loading {
                failQueued(where: { $0.model.id == worker.model.id },
                           with: InferenceError(.modelLoadFailed,
                                                "模型 \(worker.model.id.rawValue) 加载时工作进程退出（状态 \(status)）"))
            } else if let id = worker.requestID {
                requeueAfterCrash(id, status: status)
            }
        }
        dispatch()
    }

    private func requeueAfterCrash(_ id: String, status: Int32) {
        guard var item = pending[id] else { return }
        if item.cancelDeadline != nil {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        // configure 已失败（或尚无可用模型）：没有进程能接手，直接失败，不放回队列。
        if configError != nil || current == nil {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(configError ?? InferenceError(
                .workerCrashed, "工作进程异常退出（状态 \(status)），且没有可用模型")))
            return
        }
        item.attempts += 1
        if item.attempts >= Self.maxCrashAttempts {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(
                InferenceError(.workerCrashed, "工作进程两次异常退出（最后状态 \(status)）")))
            return
        }
        // 非显式请求跟随 configure 的模型（旧模型的进程可能是在切换后崩溃的）。
        if !item.explicit, let configured, item.model.id != configured.info.id {
            if let error = Self.checkVoiceAndLanguage(item.request, config: configured.info.config) {
                pending.removeValue(forKey: id)
                item.reply.resume(returning: .failure(error))
                return
            }
            item.model = configured.info
        }
        item.workerID = nil
        pending[id] = item
        queue.insert(id, at: 0)
    }
}

// MARK: - 通道收缩、内存压力、空闲回收

extension Scheduler {
    /// 非 stopping 的进程超过有效通道数时，多出来的退役：先空闲、再加载中、最后忙的（都从新的开始）。
    func enforceLaneLimit() {
        let active = workers.values.filter { $0.state != .stopping }
        let excess = active.count - effectiveLanes
        guard excess > 0 else { return }
        let order: [WorkerStatus.State] = [.idle, .loading, .busy]
        let victims = active
            .sorted { lhs, rhs in
                let l = order.firstIndex(of: lhs.state) ?? 0, r = order.firstIndex(of: rhs.state) ?? 0
                return l != r ? l < r : lhs.id > rhs.id
            }
            .prefix(excess)
            .map(\.id)
        for workerID in victims { retire(workerID) }
    }

    func handlePressure(_ level: MemoryPressureLevel) {
        let idle = workers.values.filter { $0.state == .idle }.map(\.id).sorted()
        for workerID in idle { stopWorker(workerID) }
        stopIdleLlm(olderThan: nil)
        switch level {
        case .warning:
            schedulerLog.notice("内存压力 warning：结束 \(idle.count) 个空闲进程")
            if pressureUntil != nil { pressureUntil = now() + pressureRecovery }
        case .critical:
            schedulerLog.notice("内存压力 critical：有效通道限为 1")
            pressureUntil = now() + pressureRecovery
            enforceLaneLimit()
        }
        dispatch()
    }

    func handleTick() {
        let instant = now()
        expireCancels(at: instant)
        expireEarlyCancels(at: instant)
        expireLlmCancels(at: instant)
        if let until = pressureUntil, instant >= until {
            pressureUntil = nil
            schedulerLog.info("内存压力解除，恢复通道数 \(self.effectiveLanes)")
        }
        reapIdleWorkers(at: instant)
        stopIdleLlm(olderThan: instant)
        dispatch()
    }

    /// 空闲超过 idleTimeout 的进程结束。
    private func reapIdleWorkers(at instant: ContinuousClock.Instant) {
        let expired = workers.values
            .filter { worker in
                worker.state == .idle && (worker.idleSince.map { $0 + idleTimeout <= instant } ?? false)
            }
            .map(\.id)
            .sorted()
        for workerID in expired { stopWorker(workerID) }
    }
}
