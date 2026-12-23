// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 渲染器端到端：10 万字样本建项目 → Rust Renderer → XpcTtsEngine → 真推理服务，
// 渲染第一章正文前 20 句，核对缓存文件和状态。没有 AW_MODELS_DIR 时跳过。

import AVFoundation
import AWCore
import XCTest
@testable import Audiowright

/// 记录渲染器事件（回调在 Rust 的渲染线程上，必须立即返回）。
private final class RenderEventLog: CoreEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [CoreEvent] = []

    var events: [CoreEvent] { lock.withLock { recorded } }

    func onEvent(event: CoreEvent) {
        lock.withLock { recorded.append(event) }
    }
}

final class RendererFlowTests: XCTestCase {
    private static let segmentCount = 20
    private static let timeout: TimeInterval = 900
    private var dir: URL!

    override func setUp() async throws {
        _ = try LiveService.requireModels()
        await LiveService.killLeftovers()
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("aw-render-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        await LiveService.killLeftovers()
        if let dir { try? FileManager.default.removeItem(at: dir) }
    }

    /// 仓库里的 10 万字样本（core/testdata/xiyouji-100k.txt）。
    private static var samplePath: String {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("core/testdata/xiyouji-100k.txt").path
    }

    private func createProject() async throws -> Project {
        let session = try ImportSession.open(path: Self.samplePath)
        let dest = dir.appendingPathComponent("西游记.awproj").path
        _ = try await session.createProject(
            dest: dest,
            options: ProjectCreateOptions(structure: .flat, language: nil),
            listener: NoProgress(),
            cancel: CancelToken()
        )
        return try Project.open(path: dest)
    }

    func testRenderFirstTwentySegmentsThroughRealService() async throws {
        let config = InferenceConfiguration.current()
        let client = InferenceClient(config: { config })
        let status = try await client.status()
        let model = try XCTUnwrap(status.modelID)
        let voice = try XCTUnwrap(LiveService.sentences().first { $0.lang == "Chinese" }).voiceName

        let project = try await createProject()
        let chapter = try XCTUnwrap(project.chapters().first { $0.kind == .body && $0.narrate })
        let segments = try project.segments(chapterId: chapter.id, offset: 0, limit: UInt32(Self.segmentCount))
        XCTAssertEqual(segments.count, Self.segmentCount)

        let log = RenderEventLog()
        let renderer = try Renderer.start(
            project: project,
            engine: XpcTtsEngine(client: client),
            listener: log,
            config: RendererConfig(concurrency: UInt32(max(status.lanes, 1)), voiceIdDefault: "qwen3:\(voice)",
                                   lookahead: UInt32(Self.segmentCount), modelProfile: model.rawValue)
        )
        let started = Date()
        renderer.hintPlayback(segmentId: segments[0].id)
        try await waitUntilReady(project: project, segments: segments, log: log)
        let wall = Date().timeIntervalSince(started)
        await renderer.shutdown()

        var audioSeconds = 0.0
        for segment in try segments.map({ try project.segment(id: $0.id) }) {
            XCTAssertEqual(segment.status, .ready, "第 \(segment.idx) 句")
            if segment.kind == .pause { continue }
            let path = try XCTUnwrap(project.segmentAudioPath(segmentId: segment.id), "第 \(segment.idx) 句没有缓存文件")
            let file = try AVAudioFile(forReading: URL(fileURLWithPath: path))
            XCTAssertEqual(file.fileFormat.channelCount, 1)
            XCTAssertGreaterThan(file.length, 0)
            audioSeconds += Double(file.length) / file.fileFormat.sampleRate
        }
        let failed = log.events.filter { if case .segmentRenderFailed = $0 { return true } else { return false } }
        XCTAssertTrue(failed.isEmpty, "\(failed)")
        let chapterStatus = try project.chapterRenderStatus(chapterId: chapter.id)
        XCTAssertGreaterThanOrEqual(chapterStatus.ready, UInt32(Self.segmentCount))
        print(String(format: "M1-METRIC renderer %d 句（第一章前 %d 句），模型 %@ × %d，墙钟 %.1f s，音频 %.1f s，RTF %.2f",
                     segments.count, Self.segmentCount, model.rawValue, status.lanes, wall, audioSeconds,
                     wall / max(audioSeconds, 0.001)))
    }

    /// 开始渲染后立即 cancelAll：2 秒内不再出现新的 SegmentReady，服务端没有遗留在跑的请求。
    func testCancelAllStopsServiceWork() async throws {
        let config = InferenceConfiguration.current()
        let client = InferenceClient(config: { config })
        let status = try await client.status()
        let model = try XCTUnwrap(status.modelID)
        let voice = try XCTUnwrap(LiveService.sentences().first { $0.lang == "Chinese" }).voiceName

        let project = try await createProject()
        let chapter = try XCTUnwrap(project.chapters().first { $0.kind == .body && $0.narrate })
        let log = RenderEventLog()
        let renderer = try Renderer.start(
            project: project,
            engine: XpcTtsEngine(client: client),
            listener: log,
            config: RendererConfig(concurrency: UInt32(max(status.lanes, 1)), voiceIdDefault: "qwen3:\(voice)",
                                   lookahead: 8, modelProfile: model.rawValue)
        )
        _ = try await renderer.performBlocking { try $0.enqueueChapter(chapterId: chapter.id) }
        try await waitFor("第一句开始合成", timeout: 120) {
            log.events.contains { if case .segmentStarted = $0 { true } else { false } }
        }
        renderer.cancelAll()
        // 阻塞调用排在取消之后，返回时取消已经处理完
        _ = try await renderer.performBlocking { try $0.gcCache() }
        let readyAtCancel = Self.readyCount(log)
        try await Task.sleep(for: .seconds(2))
        XCTAssertEqual(Self.readyCount(log), readyAtCancel, "取消后 2 秒内又出现了 SegmentReady")
        let after = try await client.status()
        let busy = after.workers.filter { $0.state == .busy }
        print("M1-INFO cancelAll 后 2 s：服务排队 \(after.queued)，忙碌 worker \(busy.count)/\(after.workers.count)")
        XCTAssertEqual(after.queued, 0, "服务端还有排队的请求")
        XCTAssertTrue(busy.isEmpty, "服务端还有在跑的请求：\(busy)")
        await renderer.shutdown()
        let rendering = try project.segments(chapterId: chapter.id, offset: 0, limit: 10_000)
            .filter { $0.status == .rendering }
        XCTAssertTrue(rendering.isEmpty, "停止后还有合成中的句子")
    }

    private static func readyCount(_ log: RenderEventLog) -> Int {
        log.events.filter { if case .segmentReady = $0 { true } else { false } }.count
    }

    private func waitFor(_ what: String, timeout: TimeInterval, _ done: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !done() {
            if Date() > deadline { return XCTFail("等待超时：\(what)") }
            try await Task.sleep(for: .milliseconds(50))
        }
    }

    /// 轮询数据库直到这些句子全部就绪；引擎不可用或某句彻底失败时立即失败。
    private func waitUntilReady(project: Project, segments: [SegmentInfo], log: RenderEventLog) async throws {
        let deadline = Date().addingTimeInterval(Self.timeout)
        while Date() < deadline {
            for event in log.events {
                if case let .engineUnavailable(message) = event { return XCTFail("引擎不可用：\(message)") }
                if case let .segmentRenderFailed(_, _, message, willRetry) = event, !willRetry {
                    return XCTFail("合成失败：\(message)")
                }
            }
            let ready = try segments.allSatisfy { try project.segment(id: $0.id).status == .ready }
            if ready { return }
            try await Task.sleep(for: .seconds(1))
        }
        XCTFail("\(Self.timeout) 秒内没有渲染完")
    }
}

private final class NoProgress: ImportProgressListener, @unchecked Sendable {
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
}
