// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os
import AWInferenceProtocol
import AWWorkerProtocol

let schedulerLog = Logger(subsystem: "org.audiowright.inference", category: "Scheduler")

public enum MemoryPressureLevel: Sendable {
    case normal, warning, critical

    /// 查询系统此刻的内存状态，不依赖通知。
    public static func current() -> Self? {
        var level: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname("kern.memorystatus_vm_pressure_level", &level, &size, nil, 0) == 0 else { return nil }
        // 取值与 DISPATCH_MEMORYPRESSURE_* 相同。
        return switch level {
        case 1: .normal
        case 2: .warning
        case 4: .critical
        default: nil
        }
    }
}

/// 调度者：按内存预算启动 0–4 个工作进程，前台优先，同级先进先出。
/// 内存放得下时，不同模型的进程并存；放不下时按模型成组处理排队请求（见 Scheduler+Dispatch.swift）。
/// 模型目录在独立线程上扫描，结果缓存在 `table`，调度时不读盘。
/// 进程事件见 Scheduler+Events.swift；取消见 Scheduler+Cancel.swift；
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
        /// 已发出 terminate，在 exited 到达前仍占通道，忽略迟到的消息。
        var killed = false
        /// 当前阶段的截止时间：加载、执行或取消宽限期，空闲时为空。
        var deadline: ContinuousClock.Instant?
        var timing: SynthesisTiming.Attempt?
        /// 同批加载已有失败，在其余进程加载完成前不补位，防止交错超时无限拉起。
        var waitingForLoadRecovery = false
        /// 正在处理的请求（busy 时非空）。
        var requestID: String?
        /// 进入 idle 的时间，用于空闲回收。
        var idleSince: ContinuousClock.Instant?
        /// 最近一次 result 报告的峰值内存。
        var peakMemoryMB: Int?
        var eventTask: Task<Void, Never>?
    }

    enum Interruption { case cancelled, timedOut, suspended }

    /// 一个尚未回复的请求：排队中（workerID 为 nil）或正在某个工作进程上执行。
    struct Pending {
        let request: SynthesisRequest
        /// 保留请求的原始档位偏好，重配和重试时重新解析实际模型。
        var model: ResolvedModel
        let reply: Reply
        /// 崩溃与执行超时共用一次重试机会。
        var attempts: Int
        var workerID: Int?
        var interruption: Interruption?
        /// 因给前台让内存而中断的次数，到上限后不再中断，保证能做完。
        var suspensions = 0
        /// 换模型要先腾内存时，已有多少句别的模型的请求越过它。
        var bypassed = 0
    }

    let launcher: any WorkerLauncher
    let scanner: ModelScanner
    let now: @Sendable () -> ContinuousClock.Instant
    /// 直接查询系统此刻的内存状态；查不到时返回 nil，以最近一次通知为准。
    let currentPressure: @Sendable () -> MemoryPressureLevel?
    let idleTimeout: Duration
    let loadTimeout: Duration
    let synthesisTimeout: Duration
    let firstAudioTimeout: Duration
    var speeds: [ModelID: [String: SynthesisTiming]] = [:]
    let cancelGrace: Duration
    let pressureRecovery: Duration

    var config: ServiceConfig?
    /// 自动选择的预设音色模型；克隆与设计可以独立安装。
    var configured: ResolvedModel?
    /// 最近一次扫描模型目录的结果和时间。
    var table: ModelTable?
    var tableTime: ContinuousClock.Instant?
    private var configRevision = 0
    private var appliedRevision = 0
    /// 队首请求使用的模型和通道数（状态显示用）；没有请求时保持最近一次的值。
    var current: ResolvedModel?
    /// 自动选择预设音色失败的原因。
    var configError: InferenceError?
    var workers: [Int: Worker] = [:]
    var nextWorkerID = 0
    var reservations: [UUID: Reservation] = [:]
    /// App 侧进程占用的预算：请求 id → 预留凭据。
    var holds: [String: UUID] = [:]
    /// 已归还的占用请求。XPC 不保证先后，迟到或重复的占用据此拒绝。
    var releasedHolds: [(id: String, at: ContinuousClock.Instant)] = []
    var generationTasks: [String: Task<GeneratedAudio, Error>] = [:]
    /// 排队中的请求，前台在前，同级按提交顺序排列。
    var queue: [String] = []
    var pending: [String: Pending] = [:]
    /// critical 内存压力的恢复时间；非空时有效通道数不超过 1（不改动 configured/current 的通道数）。
    var pressureUntil: ContinuousClock.Instant?
    var pressureLevel = MemoryPressureLevel.normal
    var backoff = PressureBackoff()
    /// warning 时继续提供语音合成，暂停接纳额外的生成进程。
    var generationBlockedUntil: ContinuousClock.Instant?
    /// 先于 submit 到达的取消（XPC 的 synthesize 和 cancel 处理顺序不保证），按记下的先后排列。
    var earlyCancels: [(id: String, at: ContinuousClock.Instant)] = []

    public init(launcher: any WorkerLauncher,
                scan: @escaping @Sendable (URL) -> ModelTable = { ModelCatalog(root: $0).table() },
                scanTimeout: Duration = .seconds(10),
                now: @escaping @Sendable () -> ContinuousClock.Instant = { .now },
                currentPressure: @escaping @Sendable () -> MemoryPressureLevel? = { nil },
                idleTimeout: Duration = .seconds(600), cancelGrace: Duration = .seconds(2),
                pressureRecovery: Duration = .seconds(300),
                loadTimeout: Duration = .seconds(120), synthesisTimeout: Duration = .seconds(300),
                firstAudioTimeout: Duration = .seconds(60)) {
        self.launcher = launcher
        scanner = ModelScanner(timeout: scanTimeout, scan: scan)
        self.now = now
        self.currentPressure = currentPressure
        self.idleTimeout = idleTimeout
        self.loadTimeout = loadTimeout
        self.synthesisTimeout = synthesisTimeout
        self.firstAudioTimeout = firstAudioTimeout
        self.cancelGrace = cancelGrace
        self.pressureRecovery = pressureRecovery
    }

    deinit {
        for worker in workers.values { worker.eventTask?.cancel() }
        for item in pending.values {
            item.reply.resume(returning: .failure(InferenceError(.serviceUnavailable, "调度者已释放")))
        }
    }

    // MARK: - 公开 API

    /// 目录扫描期间不占用调度者：取消、状态查询和其他请求照常处理。
    public func configure(_ config: ServiceConfig) async -> ServiceStatus {
        configRevision += 1
        let revision = configRevision
        var scanned: ModelTable?
        var failure: InferenceError?
        do throws(InferenceError) {
            scanned = try await scanner.table(root: config.modelsRoot)
        } catch {
            failure = error
        }
        // 扫描期间已应用了更新的配置：不能再用旧的覆盖。
        guard revision > appliedRevision else { return status() }
        appliedRevision = revision
        self.config = config
        if let scanned {
            remember(scanned)
        } else if table?.root != ModelScanner.url(config.modelsRoot) {
            table = nil
        } else {
            // 同一目录之前读成功过：盘暂时没响应时沿用，已加载的进程可以继续做。
            schedulerLog.error("模型目录没有响应，沿用上次的扫描结果")
            failure = nil
        }
        if reservations.count + workers.count > maxLanes || !fitsMemoryBudget(0) {
            stopAuxiliaryGeneration()
        }
        applyConfig(scanFailure: failure)
        return status()
    }

    public func submit(_ request: SynthesisRequest) async -> Result<SynthesisOutput, InferenceError> {
        do throws(InferenceError) {
            try admit(request.id)
            let validated = try request.validated()
            let model: ResolvedModel
            if let ready = try? target(for: validated), !shouldRescan(ready) {
                model = ready
            } else {
                await rescanIfUseful(for: validated)
                // 等待扫描期间可能到达取消，或同一 id 又提交了一次。
                try admit(request.id)
                model = try target(for: validated)
            }
            if !validated.foreground { try reconsiderBackground() }
            return await withCheckedContinuation { reply in
                pending[validated.id] = Pending(request: validated, model: model, reply: reply, attempts: 0)
                insertQueued(validated)
                dispatch()
            }
        } catch {
            return .failure(error)
        }
    }

    private func admit(_ id: String) throws(InferenceError) {
        if takeEarlyCancel(id) {
            schedulerLog.info("请求在提交前已被取消 id=\(id, privacy: .public)")
            throw Self.cancelledError
        }
        guard config != nil else { throw InferenceError(.invalidRequest, "尚未 configure") }
        guard pending[id] == nil, generationTasks[id] == nil else {
            throw InferenceError(.invalidRequest, "请求 id 重复：\(id)")
        }
    }

    /// 取消排队中或执行中的请求；未知 id 记作“先到的取消”（见 Scheduler+Cancel.swift），已在等取消确认的忽略。
    public func cancel(id: String) { cancelRequest(id) }

    public func status() -> ServiceStatus {
        let list = workers.values.sorted { $0.id < $1.id }.map {
            WorkerStatus(pid: $0.handle.pid, modelID: $0.model.id, state: $0.state, peakMemoryMB: $0.peakMemoryMB)
        }
        return ServiceStatus(configured: config != nil, modelID: current?.info.id, lanes: effectiveLanes,
                             degradedReason: current?.degradedReason ?? (current == nil ? configError?.message : nil),
                             queued: queue.count, workers: list, pausedReason: pausedReason)
    }

    /// 内存压力：warning 结束空闲进程；critical 不再开始新的后台句（在做的那句做完），通道限为 1，
    /// 直至收到 normal 并过了冷却时间，或恢复期限到达。
    public func memoryPressure(_ level: MemoryPressureLevel) { handlePressure(level) }

    /// 立刻结束没有在途请求的工作进程（与内存压力 warning 相同的回收，但不改通道限制），
    /// 返回结束的个数。在忙的不动；之后来请求会重新拉起。用于 8 GB 档逐句回听前先释放 TTS 内存。
    public func unloadIdleWorkers() -> Int {
        let stopped = stopIdleWorkers()
        schedulerLog.notice("按要求卸载 \(stopped) 个空闲进程")
        dispatch()
        return stopped
    }

    /// 处理各进程的加载、合成及取消超时、压力恢复和空闲回收；生产环境每秒调用一次。
    public func tick() { handleTick() }

    // MARK: - 模型识别

    /// 自动克隆因缺模型降档时，隔这么久重看一次目录，装好 1.7B 后不必重启。
    private static let rescanInterval: Duration = .seconds(30)

    private func remember(_ scanned: ModelTable) {
        table = scanned
        tableTime = now()
    }

    private func shouldRescan(_ model: ResolvedModel) -> Bool {
        guard let tableTime else { return true }
        return model.degradedReason != nil && now() - tableTime >= Self.rescanInterval
    }

    /// 外置盘晚挂载、模型刚装好时可恢复。参数错误与目录无关，不必重扫。
    private func rescanIfUseful(for request: SynthesisRequest) async {
        do throws(InferenceError) {
            _ = try target(for: request)
        } catch {
            guard [.modelNotFound, .modelLoadFailed, .serviceUnavailable].contains(error.kind) else { return }
        }
        guard let root = config?.modelsRoot else { return }
        do throws(InferenceError) {
            let scanned = try await scanner.table(root: root)
            guard root == config?.modelsRoot else { return }
            let recovering = configError != nil
            remember(scanned)
            if recovering { applyConfig(scanFailure: nil) }
        } catch {
            schedulerLog.error("重新扫描模型目录失败：\(error.message, privacy: .public)")
            if table == nil { configError = error }
            tableTime = now()
        }
    }

    /// 按当前配置和目录内容重新选档。排队请求全部重新解析，避免克隆被改绑到预设模型，或继续使用旧目录的权重。
    private func applyConfig(scanFailure: InferenceError?) {
        guard let config else { return }
        configError = nil
        configured = nil
        do throws(InferenceError) {
            guard let table else { throw scanFailure ?? InferenceError(.modelNotFound, "尚未读取模型目录") }
            configured = try table.resolve(limitMB: config.memoryLimitMB,
                                           requested: config.preferSmall == true ? .qwen3CustomVoice0_6B : nil,
                                           maxLanes: config.maxLanes)
        } catch {
            schedulerLog.error("configure 失败：\(error.message, privacy: .public)")
            configError = error
        }
        for id in queue {
            guard let item = pending[id] else { continue }
            do throws(InferenceError) {
                pending[id]?.model = try target(for: item.request)
            } catch {
                queue.removeAll { $0 == id }
                pending.removeValue(forKey: id)?.reply.resume(returning: .failure(error))
            }
        }
        current = queue.first.flatMap { pending[$0] }.flatMap { runnable($0) ? $0.model : nil } ?? configured
        retireObsoleteWorkers()
        enforceLaneLimit()
        dispatch()
    }

    /// 排队请求还要用的、快照没变的克隆和设计进程保留；其余退役。
    private func retireObsoleteWorkers() {
        let demanded = queue.compactMap { pending[$0]?.model.info }
        retireWorkers { worker in
            if demanded.contains(worker.model) { return false }
            guard table?.find(worker.model.id) == worker.model else { return true }
            return worker.model.id.isCustomVoice && worker.model != configured?.info
        }
    }

    /// 预设音色、克隆和设计共用这一条路径，包括重配、压力恢复与崩溃重试。
    func target(for request: SynthesisRequest) throws(InferenceError) -> ResolvedModel {
        // 只在本次解析的副本上选择档位，排队请求保留自动模式，重配时才能切回高档。
        var validated = request
        if validated.model == nil {
            if validated.designPrompt != nil {
                validated.model = .voiceDesign17B
            } else if validated.referencePCM != nil {
                validated.model = config?.preferSmall == true ? .base06B : .base17B
            }
        }
        guard let config else { throw InferenceError(.invalidRequest, "尚未 configure") }
        let target: ResolvedModel
        if let wanted = validated.model {
            guard let models = table else { throw configError ?? InferenceError(.modelNotFound, "尚未读取模型目录") }
            var info = models.find(wanted)
            var reason: String?
            if wanted == .base17B, info == nil || MemoryBudget.lanes(limitMB: memoryLimitMB, for: wanted) == 0 {
                reason = info == nil ? "缺少 1.7B 克隆模型，已改用 0.6B" : "内存不足，已改用 0.6B 克隆模型"
                info = models.find(.base06B)
            }
            guard let info else {
                let name = reason == nil ? wanted.rawValue : ModelID.base06B.rawValue
                throw InferenceError(.modelNotFound, "找不到可用模型 \(name)（目录：\(config.modelsRoot)）")
            }
            let lanes = MemoryBudget.lanes(limitMB: memoryLimitMB, for: info.id, maxLanes: maxLanes)
            guard lanes > 0 else {
                throw InferenceError(.invalidRequest, "预留播放内存后，当前预算不足以加载 \(info.id.rawValue)")
            }
            target = ResolvedModel(info: info, lanes: lanes, degradedReason: reason)
        } else if let configured {
            target = configured
        } else {
            throw configError ?? InferenceError(.modelNotFound, "找不到预设音色模型")
        }
        let capabilities = target.info.config
        if target.info.id.isCustomVoice && !capabilities.voices.contains(request.voice) {
            throw InferenceError(.unsupportedVoice,
                                 "不支持的音色 \(request.voice)，可用：\(capabilities.voices.joined(separator: ", "))")
        }
        if !capabilities.languages.contains(request.language) {
            throw InferenceError(.unsupportedLanguage,
                                 "不支持的语言 \(request.language)，可用：\(capabilities.languages.joined(separator: ", "))")
        }
        return target
    }

    func insertQueued(_ request: SynthesisRequest, retry: Bool = false) {
        if request.foreground && retry {
            queue.insert(request.id, at: 0)
        } else if request.foreground || retry {
            let firstBackground = queue.firstIndex { pending[$0]?.request.foreground == false } ?? queue.endIndex
            queue.insert(request.id, at: firstBackground)
        } else {
            queue.append(request.id)
        }
    }
}
