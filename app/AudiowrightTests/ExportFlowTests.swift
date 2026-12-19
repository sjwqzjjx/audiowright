// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 导出端到端：Swift AAC 适配器；10 万字样本建项目 → 真推理服务渲染前两章 → export_book
// 整本 M4B 与每章 M4A + SRT → AVAsset 核对章节数和时长。没有 AW_MODELS_DIR 时跳过端到端那条。

import AVFoundation
import AWCore
import XCTest
@testable import Audiowright

private final class EventLog: CoreEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [CoreEvent] = []
    var events: [CoreEvent] { lock.withLock { recorded } }
    func onEvent(event: CoreEvent) { lock.withLock { recorded.append(event) } }
}

private final class ProgressLog: ExportListener, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [ExportProgress] = []
    private var written: [ExportedFile] = []
    var events: [ExportProgress] { lock.withLock { recorded } }
    var finished: [ExportedFile] { lock.withLock { written } }
    func onProgress(progress: ExportProgress) { lock.withLock { recorded.append(progress) } }
    func onFileFinished(file: ExportedFile) { lock.withLock { written.append(file) } }
}

private final class Silent: ImportProgressListener, @unchecked Sendable {
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
}

final class ExportFlowTests: XCTestCase {
    private static let renderTimeout: TimeInterval = 3600
    private static let sampleRate = 24_000.0
    /// 1 个 AAC 帧的时长（秒）。
    private static let frame = 1024.0 / sampleRate
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("aw-export-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        if LiveService.modelsDirectory != nil { await LiveService.killLeftovers() }
        if let dir { try? FileManager.default.removeItem(at: dir) }
    }

    func testAdapterEncodesSine() throws {
        let adapter = AacFrameEncoderAdapter()
        let setup = try adapter.begin(sampleRate: 24_000, channels: 1, bitrateKbps: 64)
        XCTAssertEqual(setup.audioSpecificConfig, Data([0x13, 0x08]))
        XCTAssertEqual(setup.primingSamples, 2112)
        let pcm = (0..<72_000).map { Float(0.3 * sin(Double($0) * 2 * .pi * 1000 / Self.sampleRate)) }
        var frames: [Data] = []
        for start in stride(from: 0, to: pcm.count, by: 24_000) {
            let chunk = pcm[start..<min(start + 24_000, pcm.count)]
            frames += try adapter.encode(pcmF32le: chunk.withUnsafeBufferPointer { Data(buffer: $0) })
        }
        frames += try adapter.finish()
        XCTAssertEqual(frames.count, 73)
        XCTAssertThrowsError(try adapter.encode(pcmF32le: Data(count: 8)))
        // 再 begin 一次可以开始新文件
        XCTAssertEqual(try adapter.begin(sampleRate: 24_000, channels: 1, bitrateKbps: 64).primingSamples, 2112)
    }

    func testFloatsFromUnalignedData() {
        let values: [Float] = [0.5, -1, 0.25]
        var bytes = Data([0])
        bytes.append(values.withUnsafeBufferPointer { Data(buffer: $0) })
        XCTAssertEqual(AacFrameEncoderAdapter.floats(bytes.dropFirst()), values)
    }

    /// Task 取消要传到 Rust：用 exportBookCancellable 时，任务一取消导出就停（不必真渲染）。
    func testTaskCancellationCancelsExport() async throws {
        let txt = dir.appendingPathComponent("小书.txt")
        try "小书\n第一章 开始\n\u{3000}\u{3000}一句。\n".write(to: txt, atomically: true, encoding: .utf8)
        let session = try ImportSession.open(path: txt.path)
        let dest = dir.appendingPathComponent("小书.awproj").path
        _ = try await session.createProject(dest: dest, options: ProjectCreateOptions(structure: .flat, language: nil),
                                            listener: Silent(), cancel: CancelToken())
        let project = try Project.open(path: dest)
        let out = dir.appendingPathComponent("cancel", isDirectory: true)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let token = CancelToken()
        let options = ExportOptions(split: .wholeBook, volumeIds: nil, outDir: out.path, bitrateKbps: 64, srt: false)
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await exportBookCancellable(project: project, options: options,
                                                   encoder: AacFrameEncoderAdapter(), listener: ProgressLog(),
                                                   cancel: token)
        }
        do {
            _ = try await task.value
            XCTFail("任务取消后导出应停下")
        } catch ExportError.Cancelled {
            // 预期：取消先于“句子未就绪”的检查
        }
        XCTAssertTrue(token.isCancelled())
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: out.path).isEmpty)
    }

    // MARK: - 端到端

    private static var samplePath: String {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("core/testdata/xiyouji-100k.txt").path
    }

    func testExportTwoChaptersEndToEnd() async throws {
        _ = try LiveService.requireModels()
        await LiveService.killLeftovers()
        let project = try await createProject()
        let chapters = try keepFirstTwoBodyChapters(project)
        let started = Date()
        try await render(project, chapters: chapters)
        let renderWall = Date().timeIntervalSince(started)

        let timelines = try chapters.map { try project.chapterTimeline(chapterId: $0.id) }
        XCTAssertTrue(timelines.allSatisfy(\.complete))
        let expected = timelines.map { Double($0.durationMs) / 1000 }

        let exportStart = Date()
        let whole = try await export(project, split: .wholeBook, into: "whole")
        let exportWall = Date().timeIntervalSince(exportStart)
        XCTAssertEqual(whole.count, 1)
        let file = try XCTUnwrap(whole.first)
        XCTAssertEqual(file.kind, .m4b)
        let asset = AVURLAsset(url: URL(fileURLWithPath: file.path))
        let duration = try await asset.load(.duration).seconds
        XCTAssertEqual(duration, expected.reduce(0, +), accuracy: Self.frame, "整本时长与时间线之和")
        let groups = try await chapterGroups(asset)
        XCTAssertEqual(groups.count, 2, "章节数")
        if groups.count == 2 {
            XCTAssertEqual(groups[1].timeRange.start.seconds, expected[0], accuracy: Self.frame, "第二章起点")
            XCTAssertEqual(groups[0].timeRange.duration.seconds, expected[0], accuracy: Self.frame)
        }
        try checkSrt(file, duration: duration)

        let perChapter = try await export(project, split: .perChapter, into: "chapters")
        XCTAssertEqual(perChapter.count, 2)
        for (index, item) in perChapter.enumerated() {
            XCTAssertEqual(item.kind, .m4a)
            XCTAssertTrue(item.path.hasSuffix(".m4a"))
            let d = try await AVURLAsset(url: URL(fileURLWithPath: item.path)).load(.duration).seconds
            XCTAssertEqual(d, expected[index], accuracy: Self.frame, "第 \(index + 1) 章时长")
            try checkSrt(item, duration: d)
        }
        print(String(format: "M1-METRIC export 两章：音频 %.1f s（%.1f + %.1f），渲染墙钟 %.1f s，整本导出 %.1f s，M4B 时长 %.3f s，%d 章",
                     expected.reduce(0, +), expected[0], expected[1], renderWall, exportWall, duration, groups.count))
    }

    private func createProject() async throws -> Project {
        let session = try ImportSession.open(path: Self.samplePath)
        let dest = dir.appendingPathComponent("西游记.awproj").path
        _ = try await session.createProject(dest: dest, options: ProjectCreateOptions(structure: .flat, language: nil),
                                            listener: Silent(), cancel: CancelToken())
        return try Project.open(path: dest)
    }

    /// 只留前两个正文章朗读，其余设为不朗读。
    private func keepFirstTwoBodyChapters(_ project: Project) throws -> [ChapterInfo] {
        let body = try project.chapters().filter { $0.kind == .body && $0.narrate }
        XCTAssertGreaterThanOrEqual(body.count, 2)
        let keep = Array(body.prefix(2))
        for chapter in try project.chapters() where !keep.contains(where: { $0.id == chapter.id }) {
            try project.setChapterNarrate(chapterId: chapter.id, narrate: false)
        }
        return keep
    }

    private func render(_ project: Project, chapters: [ChapterInfo]) async throws {
        let config = InferenceConfiguration.current()
        let client = InferenceClient(config: { config })
        let status = try await client.status()
        let model = try XCTUnwrap(status.modelID)
        let voice = try XCTUnwrap(LiveService.sentences().first { $0.lang == "Chinese" }).voiceName
        let log = EventLog()
        let renderer = try Renderer.start(
            project: project, engine: XpcTtsEngine(client: client), listener: log,
            config: RendererConfig(concurrency: UInt32(max(status.lanes, 1)), voiceIdDefault: "qwen3:\(voice)",
                                   lookahead: 8, modelProfile: model.rawValue))
        for chapter in chapters { _ = try renderer.enqueueChapter(chapterId: chapter.id) }
        defer { Task { await renderer.shutdown() } }
        let deadline = Date().addingTimeInterval(Self.renderTimeout)
        while Date() < deadline {
            for event in log.events {
                if case let .engineUnavailable(message) = event { throw XCTSkip("引擎不可用：\(message)") }
                if case let .segmentRenderFailed(_, _, message, willRetry) = event, !willRetry {
                    return XCTFail("合成失败：\(message)")
                }
            }
            let statuses = try chapters.map { try project.chapterRenderStatus(chapterId: $0.id) }
            if statuses.allSatisfy({ $0.ready == $0.total }) {
                await renderer.shutdown()
                return
            }
            try await Task.sleep(for: .seconds(2))
        }
        XCTFail("\(Self.renderTimeout) 秒内没有渲染完")
    }

    private func export(_ project: Project, split: ExportSplit, into name: String) async throws -> [ExportedFile] {
        let out = dir.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let progress = ProgressLog()
        let files = try await exportBook(
            project: project,
            options: ExportOptions(split: split, volumeIds: nil, outDir: out.path, bitrateKbps: 64, srt: true),
            encoder: AacFrameEncoderAdapter(), listener: progress, cancel: CancelToken())
        XCTAssertEqual(progress.events.last?.phase, .writing)
        XCTAssertEqual(progress.finished.map(\.path), files.map(\.path))
        let leftovers = try FileManager.default.contentsOfDirectory(atPath: out.path).filter { $0.contains(".partial") }
        XCTAssertTrue(leftovers.isEmpty, "\(leftovers)")
        return files
    }

    private func chapterGroups(_ asset: AVURLAsset) async throws -> [AVTimedMetadataGroup] {
        let locales = try await asset.load(.availableChapterLocales)
        let locale = locales.first ?? Locale(identifier: "und")
        return try await asset.loadChapterMetadataGroups(withTitleLocale: locale, containingItemsWithCommonKeys: [.commonKeyTitle])
    }

    /// SRT 存在、条目递增、最后一条不超过音频时长。
    private func checkSrt(_ file: ExportedFile, duration: Double) throws {
        let path = try XCTUnwrap(file.srtPath)
        let text = try String(contentsOfFile: path, encoding: .utf8)
        let ends = text.split(separator: "\n").filter { $0.contains(" --> ") }.map { line -> Double in
            let end = line.components(separatedBy: " --> ")[1]
            let parts = end.split(whereSeparator: { $0 == ":" || $0 == "," }).compactMap { Double($0) }
            return parts[0] * 3600 + parts[1] * 60 + parts[2] + parts[3] / 1000
        }
        XCTAssertFalse(ends.isEmpty)
        XCTAssertEqual(ends, ends.sorted())
        XCTAssertLessThanOrEqual(try XCTUnwrap(ends.last), duration + Self.frame)
    }
}
