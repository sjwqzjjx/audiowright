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
        // 目录内容可能已变（盘被拔掉、模型被删）：下一次提交前重新扫描。
        tableTime = nil
        let peers = workers.values.filter { $0.model.id == model && $0.state != .stopping }
        guard peers.isEmpty else {
            for peer in peers where peer.state == .loading {
                workers[peer.id]?.waitingForLoadRecovery = true
            }
            return
        }
        // 有快照不保证权重完整。高档全部加载失败时，仅为自动克隆重选一次低档。
        if model == .base17B {
            for id in queue {
                guard let item = pending[id], item.model.info.id == model, item.request.model == nil else { continue }
                var fallback = item.request
                fallback.model = .base06B
                guard var resolved = try? target(for: fallback) else { continue }
                resolved.degradedReason = "1.7B 克隆模型加载失败，已改用 0.6B"
                pending[id]?.model = resolved
            }
        }
        failQueued(where: { $0.model.info.id == model },
                   with: InferenceError(.modelLoadFailed, "模型 \(model.rawValue) \(reason)"))
    }

    private func resolveInterruptedRequest(_ id: String, status: Int32, waitingForAudio: Bool) {
        guard var item = pending[id] else { return }
        if item.interruption == .cancelled {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(Self.cancelledError))
            return
        }
        // 让位给前台的暂停不消耗崩溃重试次数，单独计数。只有退出后才重新排队。
        if item.interruption == .suspended { item.suspensions += 1 } else { item.attempts += 1 }
        if item.attempts >= Self.maxAttempts {
            pending.removeValue(forKey: id)
            let failure = item.interruption == .timedOut
                ? InferenceError(.timedOut, waitingForAudio ? "首音频块超时，工作进程已回收" : Self.timeoutMessage)
                : InferenceError(.workerCrashed, "工作进程异常退出（状态 \(status)）")
            item.reply.resume(returning: .failure(failure))
            return
        }
        do throws(InferenceError) {
            item.model = try target(for: item.request)
        } catch {
            pending.removeValue(forKey: id)
            item.reply.resume(returning: .failure(error))
            return
        }
        item.workerID = nil
        item.interruption = nil
        pending[id] = item
        insertQueued(item.request, retry: true)
    }
}

// MARK: - 通道收缩、内存压力、空闲回收

extension Scheduler {
    /// 配置变小或进入压力期后收缩：先按每个模型的通道数，再按总内存和压力期的单进程上限。
    /// 多出来的退役，在做的句子做完再结束。
    func enforceLaneLimit() {
        let live = workers.values.filter { $0.state != .stopping }
        var victims: [Int] = []
        for model in Set(live.map(\.model.id)) {
            let same = retirementOrder(live.filter { $0.model.id == model })
            let cap = min(MemoryBudget.lanes(limitMB: memoryLimitMB, for: model, maxLanes: maxLanes), max(1, laneLimit))
            victims += same.prefix(max(0, same.count - cap)).map(\.id)
        }
        var rest = retirementOrder(live.filter { !victims.contains($0.id) })
        func total() -> Int { rest.reduce(0) { $0 + MemoryBudget.estimatedPeakMB($1.model.id) } }
        while !rest.isEmpty, total() > synthesisLimitMB || rest.count > processLimit {
            victims.append(rest.removeFirst().id)
        }
        for workerID in victims { retire(workerID) }
    }

    /// 先空闲、再加载中、最后忙的；忙的里先后台后前台，同类从新的开始。
    func retirementOrder(_ list: [Worker]) -> [Worker] {
        func rank(_ worker: Worker) -> Int {
            switch worker.state {
            case .idle: 0
            case .loading: 1
            case .busy, .stopping: worker.requestID.flatMap { pending[$0] }?.request.foreground == true ? 3 : 2
            }
        }
        return list.sorted { rank($0) != rank($1) ? rank($0) < rank($1) : $0.id > $1.id }
    }

    /// 结束所有空闲（没有在途请求）的工作进程，返回个数。内存压力和“卸载空闲进程”共用。
    func stopIdleWorkers() -> Int {
        let idle = workers.values.filter { $0.state == .idle && $0.requestID == nil }.map(\.id).sorted()
        for workerID in idle { stopWorker(workerID) }
        return idle.count
    }

    /// 只在 critical 期间、前台要用的模型放不下时调用。同一句被中断过两次后不再中断，等它做完。
    /// 已在等取消或超时的任务沿用原截止时间，避免推迟回收。
    func suspendBackgroundForForeground() {
        for worker in workers.values {
            guard let id = worker.requestID, let item = pending[id], !item.request.foreground,
                  item.interruption == nil, item.suspensions < Self.maxSuspensions else { continue }
            retire(worker.id)
            pending[id]?.interruption = .suspended
            workers[worker.id]?.deadline = now() + cancelGrace
            worker.handle.send(.cancel(id: id))
        }
    }

    static let maxSuspensions = 2

    func handlePressure(_ level: MemoryPressureLevel) {
        let previous = pressureLevel
        pressureLevel = level
        switch level {
        case .normal:
            generationBlockedUntil = nil
            guard previous != .normal, pressureUntil != nil else { break }
            // 刚结束进程时系统常会立刻报 normal。马上重新加载又会触发 critical，所以留出冷却时间。
            pressureUntil = backoff.cooldown.map { now() + $0 }
        case .warning:
            generationBlockedUntil = now() + pressureRecovery
            stopAuxiliaryGeneration()
            let stopped = stopIdleWorkers()
            schedulerLog.notice("内存压力 warning：结束 \(stopped) 个空闲进程")
            if pressureUntil != nil { pressureUntil = now() + pressureRecovery }
        case .critical:
            schedulerLog.notice("内存压力 critical：有效通道限为 1")
            // 同一段压力里来回跳只算一次。
            if pressureUntil == nil, pending.values.contains(where: { !$0.request.foreground }) { backoff.began() }
            let loading = workers.values.filter { $0.state == .loading }.map(\.id)
            pressureUntil = now() + pressureRecovery
            _ = stopIdleWorkers()
            stopAuxiliaryGeneration()
            enforceLaneLimit()
            dispatch()
            // 只有加载到一半被停掉、又没有别的后台句在做，才算白做一次。
            if loading.contains(where: { workers[$0]?.state != .loading }), !backgroundInProgress { backoff.wasted() }
            if let refusal = backoff.refusal {
                schedulerLog.error("连续因内存不足中断，后台合成停下等待")
                failQueued(where: { !$0.request.foreground }, with: refusal)
            }
        }
        dispatch()
    }

    private var backgroundInProgress: Bool {
        workers.values.contains { worker in
            guard let item = worker.requestID.flatMap({ pending[$0] }) else { return false }
            return !item.request.foreground && item.interruption == nil
        }
    }

    /// 停下后又收到后台请求，说明用户点了重试：按系统此刻的内存状态重新判断，不等冷却。
    /// 仍是 critical 才继续拒绝。系统可能一直不报 normal，所以要主动查一次。
    func reconsiderBackground() throws(InferenceError) {
        guard let refusal = backoff.refusal else { return }
        guard (currentPressure() ?? pressureLevel) != .critical else { throw refusal }
        schedulerLog.notice("内存已缓解，按用户重试恢复后台合成")
        backoff = PressureBackoff()
        pressureUntil = nil
        pressureLevel = .normal
    }

    /// 界面和诊断用：后台请求为什么没有在做。
    var pausedReason: String? {
        if let refusal = backoff.refusal { return refusal.message }
        guard pressureUntil != nil, queue.contains(where: { pending[$0]?.request.foreground == false }) else { return nil }
        return "内存压力较高，后台合成稍后自动继续。"
    }

    func handleTick() {
        let instant = now()
        expireWorkers(at: instant)
        expireEarlyCancels(at: instant)
        if let until = generationBlockedUntil, instant >= until { generationBlockedUntil = nil }
        if let until = pressureUntil, instant >= until {
            pressureUntil = nil
            pressureLevel = .normal
            backoff.recovered()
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

/// critical 压力的退避：反复加载到一半就被打断时逐次延长冷却，三次后停下报错，不再静默循环。
/// 做完任何一句后台句都清零。
struct PressureBackoff {
    static let maxStrikes = 3
    static let message = "内存不足，后台合成已停下。请关闭其他占内存的应用，或在设置里改用轻量模型，再点重试。"

    /// 连续多少次加载白做。
    private(set) var strikes = 0
    /// 连续多少段压力影响到后台，决定冷却长短。
    private var episodes = 0
    private var completed = 0

    var refusal: InferenceError? {
        strikes >= Self.maxStrikes ? InferenceError(.serviceUnavailable, Self.message) : nil
    }

    /// normal 之后的冷却：15、30、60 秒封顶。没有后台句受影响时不需要。
    var cooldown: Duration? {
        episodes == 0 ? nil : .seconds(min(60, 15 << min(episodes - 1, 2)))
    }

    mutating func began() {
        episodes = completed >= 3 ? 1 : episodes + 1
        completed = 0
    }

    mutating func wasted() { strikes += 1 }

    mutating func finishedBackground() {
        completed += 1
        strikes = 0
    }

    /// 恢复期结束。已经报错停下的，重试时从头计次。
    mutating func recovered() {
        if strikes >= Self.maxStrikes { self = Self() }
    }
}
