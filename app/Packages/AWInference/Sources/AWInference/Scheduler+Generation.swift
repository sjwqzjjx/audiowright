// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

extension Scheduler {
    /// 仅显式请求会进入可选生成，不因重连或资源恢复自动重跑。
    public func generate(_ request: GenerationRequest, tools: GenerationTools) async throws(InferenceError) -> GeneratedAudio {
        try request.validate()
        let id = request.id.uuidString
        guard !takeEarlyCancel(id), !Task.isCancelled else { throw Self.cancelledError }
        guard pending[id] == nil, generationTasks[id] == nil else {
            throw InferenceError(.invalidRequest, "请求 id 重复")
        }
        guard let config else { throw InferenceError(.invalidRequest, "尚未 configure") }
        let task = Task { try await runGeneration(request, tools: tools, config: config) }
        generationTasks[id] = task
        defer { generationTasks[id] = nil }
        do {
            return try await withTaskCancellationHandler {
                try await task.value
            } onCancel: {
                task.cancel()
            }
        } catch is CancellationError {
            throw InferenceError(.cancelled, "已取消生成或已为前台任务释放资源。")
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.synthesisFailed, "生成音频失败：\(error.localizedDescription)")
        }
    }

    private func runGeneration(_ request: GenerationRequest, tools: GenerationTools,
                               config: ServiceConfig) async throws -> GeneratedAudio {
        let peak = MemoryBudget.generationPeakMB(request.mode)
        if let reason = MemoryBudget.generationBlockReason(request.mode, limitMB: memoryLimitMB,
                                                           physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory) {
            throw InferenceError(.serviceUnavailable, reason)
        }
        try Task.checkCancellation()
        let busy = InferenceError(.serviceUnavailable, "当前内存压力较高或通道正忙，请稍后重试或使用素材库。")
        guard canStartGeneration else { throw busy }
        let process = try await GenerationProcess.resolve(request, root: ModelScanner.url(config.modelsRoot), tools: tools)
        let kind: GenerationKind = request.mode == .music ? .music : .soundEffect
        let deadline = ContinuousClock.now + .seconds(3)
        while true {
            try Task.checkCancellation()
            guard config == self.config, canStartGeneration,
                  let task = generationTasks[request.id.uuidString] else { break }
            if let token = reserveGeneration(kind, peakMB: peak, requestStop: { task.cancel() }) {
                defer { releaseGeneration(token) }
                let result = try await process.generate()
                try Task.checkCancellation()
                return result
            }
            // 不抢正在合成的工作，只在空闲模型阻塞时请求卸载，等真实退出后再申请。
            guard ContinuousClock.now < deadline else { break }
            _ = stopIdleWorkers()
            guard workers.values.contains(where: { $0.killed }) else { break }
            try await Task.sleep(for: .milliseconds(40))
        }
        throw busy
    }
}

// MARK: - App 自己启动的进程

extension Scheduler {
    /// 参考音处理和语音识别由 App 直接启动，也要先在这里占住内存。
    /// 先记账再等空闲的 TTS 进程真正退出，等不到就退账并报错。同一 id 用 `releaseMemory` 归还。
    public func holdMemory(id: String, peakMB: Int, timeout: Duration = .seconds(10)) async throws(InferenceError) {
        guard !releasedHolds.contains(where: { $0.id == id }) else { throw Self.cancelledError }
        guard config != nil, peakMB > 0, peakMB <= MemoryBudget.generationLimitMB(memoryLimitMB) else {
            throw InferenceError(.invalidRequest, "无法为录音处理预留内存。")
        }
        // 重复的占用沿用同一份预留，一起等。
        let token = holds[id] ?? UUID()
        if holds[id] == nil {
            holds[id] = token
            reservations[token] = Reservation(kind: .voicePreparation, peakMB: peakMB, requestStop: nil)
        }
        let deadline = ContinuousClock.now + timeout
        while !fitsMemoryBudget(0) {
            _ = stopIdleWorkers()
            stopAuxiliaryGeneration()
            do {
                guard ContinuousClock.now < deadline else { throw CancellationError() }
                try await Task.sleep(for: .milliseconds(20))
            } catch {
                releaseMemory(id: id)
                throw InferenceError(.serviceUnavailable, "还有声音在合成，内存暂时不够，请稍后重试。")
            }
            // 等待期间已被取消。
            guard holds[id] == token else { throw Self.cancelledError }
        }
    }

    /// 可以重复调用，也可以先于 `holdMemory` 到达：记下来，之后同一 id 的占用不再生效。
    public func releaseMemory(id: String) {
        releasedHolds.removeAll { $0.id == id || $0.at + Self.earlyCancelTTL <= now() }
        releasedHolds.append((id: id, at: now()))
        if releasedHolds.count > Self.earlyCancelLimit { releasedHolds.removeFirst() }
        guard let token = holds.removeValue(forKey: id) else { return }
        releaseGeneration(token)
    }
}
