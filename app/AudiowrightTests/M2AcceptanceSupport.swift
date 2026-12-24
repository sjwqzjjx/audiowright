// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M2 验收的公共工具：记录合成请求的引擎、整本流程（导入 → 多人演播 → 自动选角 → 审核全部接受 →
// 自动分配声音 → 全部渲染 → 导出）、M4B 核对。只被 M2AcceptanceTests 使用。

import AVFoundation
import AWCore
import AWInferenceProtocol
import Darwin
import XCTest
@testable import Audiowright

/// 包一层真引擎，记下每个合成请求（文本、声音、情绪指令），验证 instruct 确实传到了合成请求。
final class RecordingTtsEngine: TtsEngine, @unchecked Sendable {
    struct Call {
        let text: String
        let voiceId: String
        let instruct: String?
    }

    private let inner: any TtsEngine
    private let lock = NSLock()
    private var log: [Call] = []

    init(inner: any TtsEngine) { self.inner = inner }

    var calls: [Call] { lock.withLock { log } }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        lock.withLock { log.append(Call(text: req.text, voiceId: req.voiceId, instruct: req.instruct)) }
        return try await inner.synthesize(req: req)
    }
}

/// 一本书跑完整流程的结果。
struct M2BookRun {
    let label: String
    let store: ProjectStore
    let characters: [CharacterInfo]
    let dialogue: [SegmentInfo]
    let calls: [RecordingTtsEngine.Call]
    let narrated: [ChapterInfo]
    /// 每个朗读章的时间线时长（秒）。
    let timelines: [Double]
    let book: RenderStatus
    let castingSeconds: Double
    let renderSeconds: Double
    let castingResumes: Int
    let retried: Int
    let applied: ApplyCastingResult?
}

/// 导出的一份 M4B 的实测。
struct M2ExportCheck {
    let path: String
    let duration: Double
    let sampleRate: Double
    let channels: UInt32
    let chapters: Int
    let seconds: Double
    let sizeMB: Double
}

@MainActor
enum M2Flow {
    static let renderTimeout: TimeInterval = 4 * 3600
    static let castingTimeout: TimeInterval = 2 * 3600
    /// 24 kHz 下一帧 AAC 的时长；48 kHz 时更短，按 24 kHz 放宽。
    static let frame = 1024.0 / 24_000

    static var repoRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    /// 输出目录：AW_ACCEPTANCE_OUT（脚本指定，留着成品）或临时目录。
    static func outputDirectory() throws -> URL {
        let env = ProcessInfo.processInfo.environment["AW_ACCEPTANCE_OUT"].flatMap { $0.isEmpty ? nil : $0 }
        let url = env.map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? FileManager.default.temporaryDirectory.appendingPathComponent("aw-m2-acceptance-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// 取 text 里 marker 所在行之前的部分（按行截取样本）。
    static func cut(_ text: String, before marker: String) throws -> String {
        guard let range = text.range(of: "\n" + marker) else { throw M2AcceptanceFailure("样本里找不到“\(marker)”") }
        return String(text[..<range.lowerBound]) + "\n"
    }

    // MARK: - 选角

    /// 等选角进入待审核；中途暂停（网络、接口返回不合格）像用户点“续跑”一样续跑，最多 3 次。
    static func waitCastingReview(_ model: AppModel, label: String) async throws -> Int {
        let casting = try XCTUnwrap(model.casting)
        let deadline = Date().addingTimeInterval(castingTimeout)
        var resumes = 0
        var lastLog = Date.distantPast
        while Date() < deadline {
            if !casting.isRunning, let m = casting.metrics {
                print("M25-METRICS \(label) 第\(resumes + 1)次运行 角色表 \(m.rosterRequests) 次 \(m.rosterMs) ms，"
                      + "台词 \(m.lineRequests) 次 \(m.lineMs) ms，输入 \(m.inputChars) 字符，输出 \(m.outputChars) 字符")
            }
            switch casting.phase {
            case .review:
                return resumes
            case .paused(let reason):
                guard resumes < 3 else { throw M2AcceptanceFailure("\(label) 选角暂停 \(resumes) 次后仍失败：\(reason ?? "")") }
                resumes += 1
                print("M2-INFO \(label) 选角暂停（\(reason ?? "无原因")），第 \(resumes) 次续跑")
                await model.resumeCasting()
            case .idle:
                if let error = casting.error { throw M2AcceptanceFailure("\(label) 选角没有开始：\(error)") }
            case .running:
                break
            }
            if Date().timeIntervalSince(lastLog) > 30 {
                lastLog = Date()
                print("M2-PROGRESS \(label) 选角 \(casting.done)/\(casting.total) 批")
            }
            try await Task.sleep(for: .seconds(1))
        }
        throw M2AcceptanceFailure("\(label) 选角 \(castingTimeout) 秒内没有跑完")
    }

    // MARK: - 渲染

    /// 等到全书每句都就绪或最终失败（合成中 0），返回最终失败句数。引擎不可用直接抛错。
    static func waitRendered(_ store: ProjectStore, _ renderer: RenderController, label: String) async throws -> UInt32 {
        let deadline = Date().addingTimeInterval(renderTimeout)
        var lastLog = Date.distantPast
        while Date() < deadline {
            switch renderer.state {
            case .engineUnavailable(let message), .storageUnavailable(let message):
                throw M2AcceptanceFailure("\(label) 渲染暂停：\(message)")
            default: break
            }
            await store.refreshAllStatuses()
            if let s = store.bookStatus, s.total > 0 {
                if Date().timeIntervalSince(lastLog) > 60 {
                    lastLog = Date()
                    print("M2-PROGRESS \(label) \(Date()) 就绪 \(s.ready)/\(s.total) 失败 \(s.failed) 合成中 \(s.rendering)")
                }
                if s.ready + s.failed == s.total && s.rendering == 0 { return s.failed }
            }
            try await Task.sleep(for: .seconds(5))
        }
        throw M2AcceptanceFailure("\(label) \(renderTimeout) 秒内没有渲染完")
    }

    static func failedSegments(_ store: ProjectStore) async throws -> [Int64] {
        try await allSegments(store).filter { $0.status == .failed }.map(\.id)
    }

    static func allSegments(_ store: ProjectStore) async throws -> [SegmentInfo] {
        let project = store.project
        let ids = store.chapters.filter(\.narrate).map(\.id)
        return try await Task.detached {
            try ids.flatMap { try project.segments(chapterId: $0, offset: 0, limit: UInt32.max) }
        }.value
    }

    // MARK: - 整本流程

    /// 导入 → 多人演播 → 自动选角 → 审核全部接受 → 自动分配声音 → 全部渲染。导出另做。
    static func castAndRender(model: AppModel, recorder: RecordingTtsEngine, sample: URL, out: URL,
                              label: String) async throws -> M2BookRun {
        // 1. 导入向导：最后一步选“多人演播”
        let importer = ImportStore(projectsDirectory: out.appendingPathComponent("projects", isDirectory: true))
        await importer.open(sample)
        guard importer.phase == .ready else { throw M2AcceptanceFailure("\(label) 打开样本失败：\(importer.phase)") }
        await importer.prepareNarrationChoice()
        print("M2-INFO \(label) 导入：\(importer.narratedChapterCount) 章朗读，\(importer.narratedChars) 字，语言 \(importer.language)，"
              + "推荐 \(importer.advice?.mode == .multi ? "多人演播" : "单人朗读")（\(importer.advice?.reason ?? "")）")
        importer.chooseNarration(.multi)
        guard let summary = await importer.create() else { throw M2AcceptanceFailure("\(label) 建项目失败：\(importer.phase)") }

        // 2. 建好后开始选角（OpenAI 兼容先弹发送确认，这里点“确认”）
        let castStart = Date()
        await model.finishImport(summary, narration: .multi)
        await model.beginCasting()
        if let host = model.castingConsentHost {
            print("M2-INFO \(label) 首次发送确认弹出（主机名已隐去，长度 \(host.count)），确认发送")
            await model.confirmCastingConsent()
        }
        let resumes = try await waitCastingReview(model, label: label)
        let castingSeconds = Date().timeIntervalSince(castStart)
        let casting = try XCTUnwrap(model.casting)
        let review = try XCTUnwrap(casting.review)
        print("M2-INFO \(label) 待审核：新角色 \(review.characters.count) 个，合并建议 \(review.mergeSuggestions.count) 条，选角 \(String(format: "%.1f", castingSeconds)) s")
        // 3. 审核全部接受 → 应用（自动分配声音）→ 整书合成
        casting.acceptAll()
        let renderStart = Date()
        await model.applyCasting()
        let applied = casting.lastApplied
        if let error = casting.error { throw M2AcceptanceFailure("\(label) 应用选角失败：\(error)") }
        if model.costConfirm != nil { throw M2AcceptanceFailure("\(label) 只有本机声音却弹了费用确认") }
        let store = try XCTUnwrap(model.project)
        let renderer = try XCTUnwrap(model.renderer)
        XCTAssertEqual(store.narrationMode, .multi, "\(label) 应用后是多人模式")

        // 4. 等全部渲染完；失败句像用户点“重试”一样重做一轮
        var failed = try await waitRendered(store, renderer, label: label)
        var retried = 0
        if failed > 0 {
            let ids = try await failedSegments(store)
            retried = ids.count
            for id in ids { await renderer.regenerate(id) }
            failed = try await waitRendered(store, renderer, label: label)
        }
        let renderSeconds = Date().timeIntervalSince(renderStart)
        await store.refreshAllStatuses()
        let book = try XCTUnwrap(store.bookStatus)

        let narrated = store.chapters.filter(\.narrate)
        let project = store.project
        let ids = narrated.map(\.id)
        let timelines = try await Task.detached { try ids.map { try project.chapterTimeline(chapterId: $0) } }.value
        XCTAssertTrue(timelines.allSatisfy(\.complete), "\(label) 时间线完整")
        let segments = try await allSegments(store)
        return M2BookRun(label: label, store: store, characters: store.characters,
                         dialogue: segments.filter { $0.kind == .dialogue }, calls: recorder.calls,
                         narrated: narrated, timelines: timelines.map { Double($0.durationMs) / 1000 }, book: book,
                         castingSeconds: castingSeconds, renderSeconds: renderSeconds, castingResumes: resumes,
                         retried: retried, applied: applied)
    }

    // MARK: - 断言与报告

    /// 至少 3 个角色分到互不相同的声音、无失败句、有非 neutral 情绪且 instruct 传到了合成请求。
    /// minDistinctVoices 为 nil 时不要求声音数；requireEmotion 为 false 时情绪只记录不断言。
    static func assertCasting(_ run: M2BookRun, minDistinctVoices: Int? = 3, requireEmotion: Bool = true) {
        let label = run.label
        XCTAssertEqual(run.book.failed, 0, "\(label) 失败句")
        XCTAssertEqual(run.book.ready, run.book.total, "\(label) 全书就绪")

        let speaking = run.characters.filter { !$0.isNarrator && $0.lineCount > 0 }
        let voices = Set(speaking.compactMap(\.voiceId))
        // 每个声音选一个代表角色：互不相同的声音数 = 分到不同声音的角色数上限
        print("M2-INFO \(label) 说话角色 \(speaking.count) 个，分到互不相同的声音 \(voices.count) 个")
        if let minDistinctVoices {
            XCTAssertGreaterThanOrEqual(voices.count, minDistinctVoices, "\(label) 至少 \(minDistinctVoices) 个角色分到互不相同的声音")
        }
        let usedVoices = Set(run.calls.map(\.voiceId))
        print("M2-INFO \(label) 合成请求实际用到的声音 \(usedVoices.count) 个：\(usedVoices.sorted().joined(separator: "、"))")
        for c in run.characters.sorted(by: { $0.lineCount > $1.lineCount }) {
            print("M2-CAST \(label) | \(c.name) | \(c.isNarrator ? "旁白" : "角色") | 台词 \(c.lineCount) | \(c.gender) / \(c.age) | \(c.voiceId ?? "（书的默认声音）")")
        }

        var emotions: [String: Int] = [:]
        for s in run.dialogue { emotions["\(s.emotion ?? .neutral)", default: 0] += 1 }
        let summary = emotions.sorted { $0.value > $1.value }.map { "\($0.key) \($0.value)" }.joined(separator: "，")
        print("M2-EMOTION \(label) 台词 \(run.dialogue.count) 句：\(summary)")

        let narrator = Set(run.characters.filter(\.isNarrator).map(\.id))
        let emotional = run.dialogue.filter { s in
            guard let e = s.emotion, e != .neutral else { return false }
            return !(s.characterId.map(narrator.contains) ?? true)
        }
        let instructTexts = Set(run.calls.filter { $0.instruct != nil }.map(\.text))
        let instructed = run.calls.filter { $0.instruct != nil }
        let matched = emotional.filter { instructTexts.contains($0.textSpoken) }
        let neutralTexts = Set(run.dialogue.filter { ($0.emotion ?? .neutral) == .neutral }.map(\.textSpoken))
            .subtracting(Set(emotional.map(\.textSpoken)))
        let strayInstruct = instructed.filter { neutralTexts.contains($0.text) }.count
        let samples = Set(instructed.compactMap(\.instruct)).sorted().prefix(6).joined(separator: " / ")
        print("M2-INSTRUCT \(label) 非 neutral 台词 \(emotional.count) 句，带 instruct 的合成请求 \(instructed.count) 个，"
              + "对上 \(matched.count)/\(emotional.count)，neutral 台词误带 instruct \(strayInstruct) 个；指令示例：\(samples)")
        XCTAssertEqual(matched.count, emotional.count, "\(label) 每句非 neutral 台词的合成请求都带了 instruct")
        XCTAssertEqual(strayInstruct, 0, "\(label) neutral 台词不带 instruct")
        guard requireEmotion else { return }
        XCTAssertGreaterThan(emotional.count, 0, "\(label) 至少一部分台词带非 neutral 情绪")
        XCTAssertGreaterThan(instructed.count, 0, "\(label) instruct 传到了合成请求")
    }

    // MARK: - 导出

    /// 整本导出一份 M4B 并核对：时长 = 时间线之和（每章 < 1 帧）、章节数、采样率、声道。
    static func export(_ run: M2BookRun, to dir: URL, variant: String,
                       configure: (ExportController) -> Void) async throws -> M2ExportCheck {
        // 同名成品已存在时导出会改名“（2）”：先清掉上一次的成品
        try? FileManager.default.removeItem(at: dir)
        let exporter = ExportController(store: run.store, directory: dir)
        exporter.split = .wholeBook
        configure(exporter)
        let started = Date()
        exporter.start()
        try await waitUntil("\(run.label) \(variant) 导出结束", timeout: 3600) { !exporter.isRunning }
        let seconds = Date().timeIntervalSince(started)
        guard case .finished(let files) = exporter.phase else {
            throw M2AcceptanceFailure("\(run.label) \(variant) 导出失败：\(exporter.phase)")
        }
        XCTAssertEqual(files.filter { $0.path.hasSuffix(".m4b") }.count, 1, "\(run.label) \(variant) 整本一个 M4B")
        let file = try XCTUnwrap(files.first { $0.path.hasSuffix(".m4b") })
        let asset = AVURLAsset(url: URL(fileURLWithPath: file.path))
        let duration = try await asset.load(.duration).seconds
        let audible = run.timelines.filter { $0 > 0 }
        let total = run.timelines.reduce(0, +)
        XCTAssertEqual(duration, total, accuracy: frame * Double(max(audible.count, 1)),
                       "\(run.label) \(variant) 整本时长 = 时间线之和（< 1 帧/章）")
        let locales = try await asset.load(.availableChapterLocales)
        let groups = try await asset.loadChapterMetadataGroups(withTitleLocale: locales.first ?? Locale(identifier: "und"),
                                                               containingItemsWithCommonKeys: [.commonKeyTitle])
        XCTAssertEqual(groups.count, audible.count, "\(run.label) \(variant) 章节数")
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        let track = try XCTUnwrap(tracks.first)
        let formats = try await track.load(.formatDescriptions)
        let format = try XCTUnwrap(formats.first)
        let asbd = try XCTUnwrap(CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee)
        let size = (try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int64) ?? 0
        let check = M2ExportCheck(path: file.path, duration: duration, sampleRate: asbd.mSampleRate,
                                  channels: asbd.mChannelsPerFrame, chapters: groups.count, seconds: seconds,
                                  sizeMB: Double(size) / 1_048_576)
        print(String(format: "M2-EXPORT %@ %@ 时长 %.2f s（时间线之和 %.2f s，差 %.3f s），%d 章，%.0f Hz，%u 声道，%u kbps，导出 %.1f s，%.1f MB，%@",
                     run.label, variant, duration, total, duration - total, groups.count, asbd.mSampleRate,
                     asbd.mChannelsPerFrame, exporter.bitrate, seconds, check.sizeMB, file.path))
        return check
    }
}

// MARK: - 内存采样

extension LiveService {
    /// 进程当前的物理内存占用（MB，phys_footprint）；进程已不在返回 nil。
    static func footprintMB(_ pid: pid_t) -> Int? {
        var info = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        guard result == 0 else { return nil }
        return Int(info.ri_phys_footprint / (1024 * 1024))
    }
}

/// 后台每 50 ms 采样一次推理服务与 TTS 工作进程的内存，记合计峰值（选角走云端，没有本机 LLM 进程）。
final class ProcessSampler: @unchecked Sendable {
    struct Report {
        var samples = 0
        var sawTts = false
        var maxTtsWorkers = 0
        var peakTotalMB = 0
        var peakServiceMB = 0
        var peakTtsMB = 0
    }

    private let lock = NSLock()
    private var report = Report()
    private var task: Task<Void, Never>?

    func start() {
        task = Task.detached { [self] in
            while !Task.isCancelled {
                sampleOnce()
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    func stop() -> Report {
        task?.cancel()
        sampleOnce()
        return lock.withLock { report }
    }

    private func sampleOnce() {
        func total(_ path: String) -> (count: Int, mb: Int) {
            let mbs = LiveService.pids(executable: path).compactMap(LiveService.footprintMB)
            return (mbs.count, mbs.reduce(0, +))
        }
        let service = total(LiveService.servicePath)
        let tts = total(LiveService.workerPath)
        lock.withLock {
            report.samples += 1
            report.sawTts = report.sawTts || tts.count > 0
            report.maxTtsWorkers = max(report.maxTtsWorkers, tts.count)
            report.peakTotalMB = max(report.peakTotalMB, service.mb + tts.mb)
            report.peakServiceMB = max(report.peakServiceMB, service.mb)
            report.peakTtsMB = max(report.peakTtsMB, tts.mb)
        }
    }
}
