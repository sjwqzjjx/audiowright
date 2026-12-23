// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

extension Scheduler {
    /// 后续对白、配乐与音效进程在启动前申请，退出后再归还。每个进程占一条通道。
    public enum GenerationKind: String, Sendable { case dialogue, music, soundEffect, voicePreparation }

    struct Reservation {
        let kind: GenerationKind
        let peakMB: Int
        var requestStop: (@Sendable () -> Void)?
    }

    /// 只接纳当前空余预算能容纳的后台任务。requestStop 只负责发停止信号，不能阻塞调度。
    public func reserveGeneration(_ kind: GenerationKind, peakMB: Int,
                                  requestStop: @escaping @Sendable () -> Void) -> UUID? {
        guard config != nil, canStartGeneration, peakMB > 0,
              workers.count + reservations.count < maxLanes, fitsMemoryBudget(peakMB) else { return nil }
        let token = UUID()
        reservations[token] = Reservation(kind: kind, peakMB: peakMB, requestStop: requestStop)
        return token
    }

    var canStartGeneration: Bool {
        pressureUntil == nil && generationBlockedUntil == nil && queue.isEmpty
    }

    /// 启动失败或确认退出时调用。停止信号本身不释放内存。
    public func releaseGeneration(_ token: UUID) {
        guard reservations.removeValue(forKey: token) != nil else { return }
        dispatch()
    }

    func stopAuxiliaryGeneration() {
        for (token, reservation) in reservations {
            guard let requestStop = reservation.requestStop else { continue }
            reservations[token]?.requestStop = nil
            schedulerLog.notice("请求停止后台生成：\(reservation.kind.rawValue, privacy: .public)")
            requestStop()
        }
    }

    /// 先扣播放和外部生成进程，剩下的由所有合成模型共享。
    var synthesisLimitMB: Int {
        let reserved = reservations.values.reduce(0) { $0 + $1.peakMB }
        return MemoryBudget.generationLimitMB(memoryLimitMB) - reserved
    }

    /// 含已发出终止信号但尚未退出的工作进程。
    func fitsMemoryBudget(_ peakMB: Int) -> Bool {
        let alive = workers.values.reduce(0) { $0 + MemoryBudget.estimatedPeakMB($1.model.id) }
        return synthesisLimitMB >= alive && peakMB <= synthesisLimitMB - alive
    }

    var maxLanes: Int { InferenceSettings.effectiveMaxLanes(userValue: config?.maxLanes) }

    var memoryLimitMB: Int {
        max(config?.memoryLimitMB ?? 0, InferenceSettings.minimumMemoryLimitMB)
    }

    /// 同时合成的句数上限。压力期只留一条。
    var laneLimit: Int {
        let lanes = max(0, maxLanes - reservations.count)
        return pressureUntil == nil ? lanes : min(lanes, 1)
    }

    /// 驻留进程数上限：平时只受内存约束（空闲的模型可以留着），压力期只留一个。
    var processLimit: Int { pressureUntil == nil ? .max : 1 }

    var effectiveLanes: Int {
        guard let current else { return 0 }
        let lanes = min(current.lanes, maxLanes - reservations.count,
                        synthesisLimitMB / MemoryBudget.estimatedPeakMB(current.info.id))
        return max(0, pressureUntil == nil ? lanes : min(lanes, 1))
    }
}
