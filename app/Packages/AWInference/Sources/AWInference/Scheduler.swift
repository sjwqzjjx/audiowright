// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os
import AWInferenceProtocol
import AWWorkerProtocol

let schedulerLog = Logger(subsystem: "org.audiowright.inference", category: "Scheduler")

public enum MemoryPressureLevel: Sendable { case warning, critical }

/// 调度者：按内存预算启动 0–4 个 TTS 工作进程和最多 1 个 LLM 工作进程，先进先出派发请求。
/// 派发与事件处理见 Scheduler+Dispatch.swift；LLM 见 Scheduler+Llm.swift；取消见 Scheduler+Cancel.swift；
/// 崩溃重试、通道收缩、内存压力、空闲回收见 Scheduler+Lifecycle.swift。
public actor Scheduler {
    typealias Reply = CheckedContinuation<Result<SynthesisOutput, InferenceError>, Never>

    /// 一个工作进程的记录。
    struct Worker {
        let id: Int
        let handle: any WorkerHandle
        let model: ModelInfo
        /// stopping 且 requestID 非空：做完当前请求再结束（模型切换、通道减少、压力）。
        var state: WorkerStatus.State
        /// 调度者已对它调用 terminate；之后的 exited 不触发重试。
        var killed = false
        /// 正在处理的请求（busy 时非空）。
        var requestID: String?
        /// 进入 idle 的时间，用于空闲回收。
        var idleSince: ContinuousClock.Instant?
        /// 最近一次 result 报告的峰值内存。
        var peakMemoryMB: Int?
        var eventTask: Task<Void, Never>?
    }

    /// 一个尚未回复的请求：排队中（workerID 为 nil）或正在某个工作进程上执行。
    struct Pending {
        let request: SynthesisRequest
        /// 目标模型。非显式请求跟随 configure 的结果，configure 换模型时会改绑。
        var model: ModelInfo
        /// 请求里显式指定了模型（只给测试和诊断用）。
        let explicit: Bool
        let reply: Reply
        /// 碰上工作进程崩溃的次数。
        var attempts: Int
        var workerID: Int?
        /// 执行中被取消：等工作进程确认的截止时间。非空时请求一律以 .cancelled 结束。
        var cancelDeadline: ContinuousClock.Instant?
        /// 到达顺序（TTS 与 LLM 共用一个计数），决定预算不足时轮到哪一类。
        var seq = 0
    }

    let launcher: any WorkerLauncher
    /// 启动 aw-llm-worker；nil 表示服务包里没有 LLM 工作进程。
    let llmLauncher: (any WorkerLauncher)?
    let catalog: @Sendable (URL) -> ModelCatalog
    let now: @Sendable () -> ContinuousClock.Instant
    let idleTimeout: Duration
    let cancelGrace: Duration
    let pressureRecovery: Duration

    var config: ServiceConfig?
    /// configure 选定的模型和通道数（含降级原因）；非显式请求都用它。
    var configured: ResolvedModel?
    /// 工作进程正在使用的模型和通道数；显式指定别的模型时临时切换，之后回到 configured。
    var current: ResolvedModel?
    /// configure 失败的原因；之后的 submit 都返回它。
    var configError: InferenceError?
    var workers: [Int: Worker] = [:]
    var nextWorkerID = 0
    /// 排队中的请求 id，先进先出。
    var queue: [String] = []
    var pending: [String: Pending] = [:]
    /// critical 内存压力的恢复时间；非空时有效通道数不超过 1（不改动 configured/current 的通道数）。
    var pressureUntil: ContinuousClock.Instant?
    /// 先于 submit 到达的取消（XPC 的 synthesize 和 cancel 处理顺序不保证），按记下的先后排列。
    var earlyCancels: [(id: String, at: ContinuousClock.Instant)] = []
    /// 下一个请求的到达序号。
    var nextSeq = 0

    // LLM（见 Scheduler+Llm.swift）
    /// configure 按内存上限选定的 LLM 模型；找不到时为 nil，错误记在 llmConfigError。
    var llmConfigured: ResolvedLlm?
    var llmConfigError: InferenceError?
    var llmWorker: LlmWorker?
    var llmQueue: [String] = []
    var llmPending: [String: LlmPending] = [:]

    public init(launcher: any WorkerLauncher, llmLauncher: (any WorkerLauncher)? = nil,
                catalog: @escaping @Sendable (URL) -> ModelCatalog = { ModelCatalog(root: $0) },
                now: @escaping @Sendable () -> ContinuousClock.Instant = { .now },
                idleTimeout: Duration = .seconds(600), cancelGrace: Duration = .seconds(2),
                pressureRecovery: Duration = .seconds(300)) {
        self.launcher = launcher
        self.llmLauncher = llmLauncher
        self.catalog = catalog
        self.now = now
        self.idleTimeout = idleTimeout
        self.cancelGrace = cancelGrace
        self.pressureRecovery = pressureRecovery
    }

    deinit {
        for worker in workers.values { worker.eventTask?.cancel() }
        llmWorker?.eventTask?.cancel()
        let released = InferenceError(.serviceUnavailable, "调度者已释放")
        for item in pending.values { item.reply.resume(returning: .failure(released)) }
        for item in llmPending.values { item.reply.resume(returning: .failure(released)) }
    }

    // MARK: - 公开 API

    public func configure(_ config: ServiceConfig) -> ServiceStatus {
        self.config = config
        configureLlm(config)
        do throws(InferenceError) {
            apply(try resolve(config))
        } catch {
            schedulerLog.error("configure 失败：\(error.message, privacy: .public)")
            configError = error
            configured = nil
            current = nil
            failQueued(where: { _ in true }, with: error)
            // 没有可用模型：空闲/加载中的进程立即结束，忙的做完再结束。
            retireWorkers { _ in true }
        }
        return status()
    }

    public func submit(_ request: SynthesisRequest) async -> Result<SynthesisOutput, InferenceError> {
        if takeEarlyCancel(request.id) {
            schedulerLog.info("请求在提交前已被取消 id=\(request.id, privacy: .public)")
            return .failure(Self.cancelledError)
        }
        retryFailedConfigure()
        let prepared: (request: SynthesisRequest, model: ModelInfo)
        switch prepare(request) {
        case .failure(let error): return .failure(error)
        case .success(let value): prepared = value
        }
        return await withCheckedContinuation { reply in
            enqueue(prepared.request, model: prepared.model, reply: reply)
        }
    }

    /// 取消排队中或执行中的请求；未知 id 记作“先到的取消”（见 Scheduler+Cancel.swift），已在等取消确认的忽略。
    public func cancel(id: String) { cancelRequest(id) }

    public func status() -> ServiceStatus {
        let list = workers.values.sorted { $0.id < $1.id }.map {
            WorkerStatus(pid: $0.handle.pid, modelID: $0.model.id, state: $0.state, peakMemoryMB: $0.peakMemoryMB)
        }
        let llm = llmWorker.map {
            LlmWorkerStatus(pid: $0.handle.pid, modelID: $0.model.id, state: $0.state, peakMemoryMB: $0.peakMemoryMB)
        }
        return ServiceStatus(configured: config != nil, modelID: current?.info.id, lanes: effectiveLanes,
                             degradedReason: current?.degradedReason, queued: queue.count, workers: list,
                             llmModelID: llmConfigured?.info.id, llmDegradedReason: llmConfigured?.degradedReason,
                             llmQueued: llmQueue.count, llmWorker: llm)
    }

    /// 一次 JSON 约束生成（本机 LLM）。排队、互斥驻留见 Scheduler+Llm.swift。
    public func submitLlm(_ request: LlmRequest) async -> Result<LlmOutput, InferenceError> {
        await submitLlmRequest(request)
    }

    /// 内存压力：warning 结束空闲进程；critical 另外把有效通道限为 1，直到 pressureRecovery 之后。
    public func memoryPressure(_ level: MemoryPressureLevel) { handlePressure(level) }

    /// 处理取消超时、压力恢复和空闲回收；生产环境每秒调用一次。
    public func tick() { handleTick() }

    // MARK: - 模型识别

    private func resolve(_ config: ServiceConfig) throws(InferenceError) -> ResolvedModel {
        try catalog(URL(fileURLWithPath: config.modelsRoot)).resolve(limitMB: config.memoryLimitMB, requested: nil, maxLanes: config.maxLanes)
    }

    /// configure 成功：切到识别出的模型，结束不再需要的进程并派发。
    private func apply(_ resolved: ResolvedModel) {
        let previous = configured?.info.id
        configError = nil
        configured = resolved
        current = resolved
        if previous != nil, previous != resolved.info.id { rebindQueued(to: resolved.info) }
        retireWorkers { $0.model.id != resolved.info.id }
        enforceLaneLimit()
        dispatch()
    }

    /// 上次 configure 失败（例如外置盘还没挂载）：用保存的配置重新识别一次，成功就恢复正常。
    /// 失败则保留原错误，不重复结束进程或让队列失败（此时队列已空）。
    private func retryFailedConfigure() {
        guard configError != nil, let config else { return }
        do throws(InferenceError) {
            let resolved = try resolve(config)
            schedulerLog.notice("重新识别模型成功：\(resolved.info.id.rawValue, privacy: .public)")
            apply(resolved)
        } catch {
            configError = error
        }
    }

    // MARK: - 校验

    /// 校验请求并确定目标模型；不改动状态。
    func prepare(_ raw: SynthesisRequest) -> Result<(request: SynthesisRequest, model: ModelInfo), InferenceError> {
        guard let config else { return .failure(InferenceError(.invalidRequest, "尚未 configure")) }
        if let configError { return .failure(configError) }
        guard let configured, let current else { return .failure(InferenceError(.invalidRequest, "尚未 configure")) }
        let request: SynthesisRequest
        do throws(InferenceError) {
            request = try raw.validated()
        } catch {
            return .failure(error)
        }
        guard pending[request.id] == nil, llmPending[request.id] == nil else {
            return .failure(InferenceError(.invalidRequest, "请求 id 重复：\(request.id)"))
        }
        let model: ModelInfo
        if let wanted = request.model, wanted == current.info.id {
            model = current.info
        } else if let wanted = request.model, wanted != configured.info.id {
            guard let found = catalog(URL(fileURLWithPath: config.modelsRoot)).find(wanted) else {
                return .failure(InferenceError(.modelNotFound, "找不到模型 \(wanted.rawValue)（目录：\(config.modelsRoot)）"))
            }
            model = found
        } else {
            model = configured.info
        }
        if let error = Self.checkVoiceAndLanguage(request, config: model.config) { return .failure(error) }
        return .success((request, model))
    }

    /// 按模型的 config.json 校验音色和语言（上游遇到未知音色不会报错，必须在这里拦住）。
    static func checkVoiceAndLanguage(_ request: SynthesisRequest, config: ModelConfig) -> InferenceError? {
        if !config.voices.contains(request.voice) {
            return InferenceError(.unsupportedVoice,
                                  "不支持的音色 \(request.voice)，可用：\(config.voices.joined(separator: ", "))")
        }
        if !config.languages.contains(request.language) {
            return InferenceError(.unsupportedLanguage,
                                  "不支持的语言 \(request.language)，可用：\(config.languages.joined(separator: ", "))")
        }
        return nil
    }

    /// configure 换了模型：排队中的非显式请求改绑到新模型，并按新模型重新校验音色和语言。
    func rebindQueued(to model: ModelInfo) {
        for id in queue {
            guard var item = pending[id], !item.explicit else { continue }
            if let error = Self.checkVoiceAndLanguage(item.request, config: model.config) {
                queue.removeAll { $0 == id }
                pending.removeValue(forKey: id)?.reply.resume(returning: .failure(error))
            } else {
                item.model = model
                pending[id] = item
            }
        }
    }

    func enqueue(_ request: SynthesisRequest, model: ModelInfo, reply: Reply) {
        pending[request.id] = Pending(request: request, model: model, explicit: request.model != nil,
                                      reply: reply, attempts: 0, workerID: nil, seq: takeSeq())
        queue.append(request.id)
        dispatch()
    }
}
