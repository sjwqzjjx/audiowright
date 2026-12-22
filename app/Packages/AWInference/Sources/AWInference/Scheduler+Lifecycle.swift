// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

// MARK: - 工作进程退出与崩溃重试

extension Scheduler {
    /// 执行超时和进程崩溃合计最多重试一次。
    static let maxAttempts = 2

    /// 重试后仍超时的报错（类别 `.timedOut`）。App 把它映射成 `EngineError.TimedOut`，
    /// Rust 渲染器据此不再重试（否则两层重试相乘）。
    static let timeoutMessage = "合成超时，工作进程已回收"

    /// 进程真正退出后才释放通道。强制回收时也在这里结束取消或重排超时请求。
    func workerExited(_ workerID: Int, status: Int32) {
        guard let worker = workers.removeValue(forKey: workerID) else { return }
        if !worker.killed {
            schedulerLog.error("工作进程异常退出 pid=\(worker.handle.pid) 状态=\(status)")
        }
        if worker.state == .loading {
            handleLoadFailure(worker.model.id, reason: "加载时工作进程退出（状态 \(status)）")
        } else if let id = worker.requestID {
            resolveInterruptedRequest(id, status: status, waitingForAudio: worker.timing?.firstAudio == nil)
        }
        dispatch()
    }

    /// 一个加载进程失效时让同模型的其他通道继续；最后一个也失败时才结束队列。
    func handleLoadFailure(_ model: ModelID, reason: String) {
        let peers = workers.values.filter { $0.model.id == model && $0.state != .stopping }
        guard peers.isEmpty else {
            for peer in peers where peer.state == .loading {
                workers[peer.id]?.waitingForLoadRecovery = true
            }
            return
        }
        failQueued(where: { $0.model.id == model },
                   with: InferenceError(.modelLoadFailed, "模型 \(model.rawValue) \(reason)"))
    }

    private func resolveInterruptedRequest(_ id: String, status: Int32, waitingForAudio: Bool) {
        guard var item = pending[id] else { return }
        if item.interruption == .cancelled {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        item.attempts += 1
        if configError != nil || current == nil || item.attempts >= Self.maxAttempts {
            pending.removeValue(forKey: id)
            let failure = item.interruption == .timedOut
                ? InferenceError(.timedOut, waitingForAudio ? "首音频块超时，工作进程已回收" : Self.timeoutMessage)
                : InferenceError(.workerCrashed, "工作进程异常退出（状态 \(status)）")
            item.reply.resume(returning: .failure(configError ?? failure))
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
        item.interruption = nil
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

    /// 结束所有空闲（没有在途请求）的工作进程，返回个数。内存压力和“卸载空闲进程”共用。
    func stopIdleWorkers() -> Int {
        let idle = workers.values.filter { $0.state == .idle && $0.requestID == nil }.map(\.id).sorted()
        for workerID in idle { stopWorker(workerID) }
        return idle.count
    }

    func handlePressure(_ level: MemoryPressureLevel) {
        let stopped = stopIdleWorkers()
        switch level {
        case .warning:
            schedulerLog.notice("内存压力 warning：结束 \(stopped) 个空闲进程")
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
        expireWorkers(at: instant)
        expireEarlyCancels(at: instant)
        if let until = pressureUntil, instant >= until {
            pressureUntil = nil
            schedulerLog.info("内存压力解除，恢复通道数 \(self.effectiveLanes)")
        }
        reapIdleWorkers(at: instant)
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
