// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation
import Observation

/// 诊断包只取 lines。正文、地址、凭据和自由格式的错误说明都不进入日志。
@Observable
@MainActor
final class RenderEventLog {
    static let capacity = 300
    private(set) var lines: [String] = []
    private var origin: Date?

    /// 调试时可在当前会话主动开启原始时间、句子编号和章节编号关联。只留在内存，关闭即清除。
    private(set) var debugLines: [String] = []
    private(set) var debugEnabled = false

    func setDebugEnabled(_ enabled: Bool) {
        debugEnabled = enabled
        if !enabled { debugLines.removeAll() }
    }

    func clear() {
        setDebugEnabled(false)
        lines.removeAll()
        origin = nil
    }

    func record(_ event: CoreEvent, at date: Date = .now) {
        let summary = Self.describe(event)
        append(summary, at: date)
        guard debugEnabled else { return }
        let ids: String = switch event {
        case let .segmentStarted(id, chapter), let .segmentReady(id, chapter, _, _),
             let .segmentRenderFailed(id, chapter, _, _):
            " id=\(id) chapter=\(chapter)"
        case let .chapterReady(chapter): " chapter=\(chapter)"
        default: ""
        }
        debugLines.append("\(date.timeIntervalSince1970) \(summary)\(ids)")
        if debugLines.count > Self.capacity { debugLines.removeFirst() }
    }

    /// 只接受已知的内部事件名，避免调用方把错误原文当作备注写进包。
    func note(_ text: String, at date: Date = .now) {
        guard text == "casting_drain_timeout" else { return }
        append("casting_drain_timeout", at: date)
    }

    private func append(_ summary: String, at date: Date) {
        if origin == nil { origin = date }
        let elapsed = max(0, date.timeIntervalSince(origin ?? date))
        lines.append("elapsed_ms=\(Int(elapsed * 1000)) \(summary)")
        if lines.count > Self.capacity { lines.removeFirst() }
    }

    static func describe(_ event: CoreEvent) -> String {
        switch event {
        case .segmentStarted: "segment_started"
        case let .segmentReady(_, _, durationMs, cached):
            "segment_ready duration_ms=\(durationMs) cached=\(cached)"
        case let .segmentRenderFailed(_, _, _, willRetry):
            "segment_failed will_retry=\(willRetry)"
        case .chapterReady: "chapter_ready"
        case let .progress(q, r, f): "progress queued=\(q) ready=\(r) failed=\(f)"
        case .engineUnavailable: "engine_unavailable"
        case let .cloudPaused(reason, _, limited): "cloud_paused reason=\(reason) limited_requests=\(limited)"
        case .storageUnavailable: "storage_unavailable"
        case let .cloudSpendLimitReached(spent, limit, _): "cloud_spend_limit spent=\(spent) limit=\(limit)"
        case let .cloudVoiceBlocked(segments, _): "cloud_voice_blocked segments=\(segments)"
        case let .renderStalled(since): "render_stalled since_ms=\(since)"
        case .idle: "idle"
        case .segmentDone, .segmentFailed, .segmentCancelled: "legacy_batch_event"
        }
    }
}

/// 诊断包：环境、设置（不含任何地址和凭据）、本书的统计数字、渲染状态与最近事件。
/// 不含书名、作者、正文、文件路径、接口地址、密钥。
@MainActor
enum Diagnostics {
    /// 收集诊断信息：文件名 → 内容。
    static func report(model: AppModel) async -> [String: String] {
        let project = model.project
        var files: [String: String] = [:]
        files["environment.txt"] = environment()
        files["settings.txt"] = settings(model.settings, secrets: model.credentials, engine: model.engine)
        if let client = model.client {
            // 降级原因是中文说明，可能带模型目录路径：不写进诊断包，只记有没有
            let status: ServiceStatus?
            do { status = try await client.status() } catch { status = nil }
            files["inference.txt"] = status.map(inference) ?? "status=unreachable\n"
        }
        // 等待服务与数据库时可能切书，不能把两个项目的统计混进同一份报告。
        guard let project, project === model.project else { return files }
        let stats = await book(project)
        guard project === model.project else { return files }
        files["book.txt"] = stats
        if let renderer = model.renderer, renderer.store === project {
            let metrics = await renderer.cloudMetrics()
            guard renderer === model.renderer, project === model.project else { return files }
            files["renderer.txt"] = rendererState(renderer) + (metrics.map(cloudSummary) ?? "")
            files["events.txt"] = renderer.eventLog.lines.joined(separator: "\n") + "\n"
        }
        return files
    }

    /// 写成 zip 放进 directory，返回 zip 的位置。
    static func export(model: AppModel, to directory: URL) async throws -> URL {
        let files = await report(model: model)
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyyMMdd-HHmmss"
        let name = "audiowright-diagnostics-\(f.string(from: .now))"
        let work = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let folder = work.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: work) }
        for (file, text) in files {
            try text.write(to: folder.appendingPathComponent(file), atomically: true, encoding: .utf8)
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let zip = directory.appendingPathComponent("\(name).zip")
        try? FileManager.default.removeItem(at: zip)
        try await run("/usr/bin/ditto", ["-c", "-k", "--keepParent", folder.path, zip.path])
        return zip
    }

    nonisolated static func run(_ tool: String, _ args: [String]) async throws {
        try await Task.detached {
            let p = Process()
            p.executableURL = URL(fileURLWithPath: tool)
            p.arguments = args
            try p.run()
            p.waitUntilExit()
            guard p.terminationStatus == 0 else {
                throw CocoaError(.fileWriteUnknown,
                                 userInfo: [NSLocalizedDescriptionKey: "打包诊断信息失败（\(p.terminationStatus)）"])
            }
        }.value
    }

    private static func environment() -> String {
        let info = Bundle.main.infoDictionary
        let pi = ProcessInfo.processInfo
        return lines([
            ("app_version", info?["CFBundleShortVersionString"] as? String ?? "?"),
            ("app_build", info?["CFBundleVersion"] as? String ?? "?"),
            ("macos", pi.operatingSystemVersionString),
            ("physical_memory_mb", "\(pi.physicalMemory / 1_048_576)"),
            ("cpu_count", "\(pi.activeProcessorCount)"),
            ("thermal_state", "\(pi.thermalState.rawValue)"),
        ])
    }

    private static func settings(_ s: AppSettings, secrets: any SecretStore, engine: EngineStatusStore) -> String {
        let profile = s.renderProfile
        return lines([
            ("memory_limit_mb", "\(s.serviceConfig.memoryLimitMB)"),
            ("max_lanes", "\(s.serviceConfig.maxLanes)"),
            ("render_model", profile.modelID.rawValue),
            ("render_lanes", "\(profile.lanes)"),
            ("engine_status", engine.shortLabel),
            ("casting_engine", "openai"),
            ("openai_configured", "\(s.openAIConfigured)"),
            ("openai_key_saved", "\(secrets.getSecret(name: CredentialName.openAIKey) != nil)"),
            ("volc_configured", "\(s.volcConfigured(secrets: secrets))"),
            ("local_only", "\(s.localOnly)"),
            ("volc_price_micro_per_10k", "\(s.volcPriceMicro)"),
            ("spend_limit_micro", s.cloudSpendLimitMicro.map(String.init) ?? "none"),
        ])
    }

    /// 推理服务的数字：TTS 模型、通道、排队、各工作进程的状态和峰值内存。
    static func inference(_ s: ServiceStatus) -> String {
        var rows: [(String, String)] = [
            ("configured", "\(s.configured)"),
            ("tts_model", s.modelID?.rawValue ?? "none"),
            ("lanes", "\(s.lanes)"),
            ("tts_queued", "\(s.queued)"),
            ("tts_degraded", "\(s.degradedReason != nil)"),
            ("tts_workers", "\(s.workers.count)"),
        ]
        for (i, w) in s.workers.enumerated() {
            rows.append(("tts_worker_\(i + 1)", "model=\(w.modelID.rawValue) state=\(w.state.rawValue) peak_mb=\(w.peakMemoryMB.map(String.init) ?? "unknown")"))
        }
        return lines(rows)
    }

    private static func book(_ store: ProjectStore) async -> String {
        let cloudVoices = await store.write { try $0.cloudVoicesInUse().count } ?? 0
        var rows: [(String, String)] = [
            ("language", ["zh", "en"].contains(store.summary.language) ? store.summary.language : "other"),
            ("structure", store.structure == .volumes ? "volumes" : "flat"),
            ("narration_mode", store.narrationMode == .single ? "single" : "multi"),
            ("volumes", "\(store.summary.volumeCount)"),
            ("chapters", "\(store.summary.chapterCount)"),
            ("segments", "\(store.summary.segmentCount)"),
            ("chars", "\(store.summary.charCount)"),
            ("characters", "\(store.characters.count)"),
            ("characters_with_voice", "\(store.characters.filter { $0.voiceId != nil }.count)"),
            ("cloud_voices_in_use", "\(cloudVoices)"),
        ]
        if let s = store.bookStatus {
            rows += [("book_total", "\(s.total)"), ("book_ready", "\(s.ready)"), ("book_failed", "\(s.failed)"),
                     ("book_rendering", "\(s.rendering)")]
        }
        for (i, c) in store.chapters.enumerated() {
            guard let s = store.chapterStatus[c.id] else { continue }
            rows.append(("chapter_\(i + 1)", "narrate=\(c.narrate) total=\(s.total) ready=\(s.ready) failed=\(s.failed)"))
        }
        return lines(rows)
    }

    /// 只导出计数、耗时与金额，核账明细和时间戳留在项目内。
    static func cloudSummary(_ m: CloudRenderMetrics) -> String {
        lines([
            ("cloud_logical_calls", "\(m.logicalCalls)"), ("cloud_http_requests", "\(m.httpRequests)"),
            ("cloud_request_chars", "\(m.requestChars)"), ("cloud_retries", "\(m.retries)"),
            ("cloud_http_ms", "\(m.httpMs)"), ("cloud_attempt_ms", "\(m.attemptMs)"),
            ("cloud_retry_wait_ms", "\(m.retryWaitMs)"), ("cloud_concurrency", "\(m.concurrency)"),
            ("cloud_reserved_micro_yuan", "\(m.reservedMicroYuan)"),
            ("cloud_unknown_requests", "\(m.unknownRequests)"),
            ("cloud_unknown_micro_yuan", "\(m.unknownMicroYuan)"),
        ])
    }

    private static func rendererState(_ r: RenderController) -> String {
        let state: String = switch r.state {
        case .stopped: "stopped"
        case .running: "running"
        case .paused: "paused"
        case .idle: "idle"
        case .engineUnavailable: "engine_unavailable"
        case .storageUnavailable: "storage_unavailable"
        }
        return lines([
            ("state", state),
            ("queued", "\(r.queued)"), ("ready", "\(r.ready)"), ("failed", "\(r.failed)"),
            ("stalled_since_ms", r.stalledSinceMs.map(String.init) ?? "none"),
            ("cloud_blocked_segments", r.cloudBlock.map { "\($0.segments)" } ?? "none"),
            ("spend_limit_reached", "\(r.spendLimitMessage != nil)"),
            ("cloud_enabled", "\(r.cloud?.volc != nil)"),
            ("paused_for_casting", "\(r.pausedForCasting)"),
            ("held_for_casting", "\(r.isHeldForCasting)"),
        ])
    }

    private static func lines(_ rows: [(String, String)]) -> String {
        rows.map { "\($0.0)=\($0.1)" }.joined(separator: "\n") + "\n"
    }
}

extension AppModel {
    /// 横幅“导出诊断包”：写到导出目录并在访达里显示。
    func exportDiagnostics() async {
        do {
            let zip = try await Diagnostics.export(model: self, to: settings.exportDirectory)
            WorkspaceReveal.reveal(zip)
        } catch {
            banner = "导出诊断包失败：\(CoreErrorText.message(error))"
        }
    }
}
