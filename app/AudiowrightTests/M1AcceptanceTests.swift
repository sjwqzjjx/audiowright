// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M1 验收（端到端，只在 AW_ACCEPTANCE=1 且有 AW_MODELS_DIR 时跑，用 scripts/m1-acceptance.sh）：
// 10 万字样本经 ImportStore 导入 → ProjectStore + RenderController（真推理服务、真模型）全书渲染 →
// ExportController 导出整本 M4B → AVAsset 核对章节数、时长与时间线之和（< 1 帧/章）、无失败句。

import AVFoundation
import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class M1AcceptanceTests: XCTestCase {
    private static let renderTimeout: TimeInterval = 4 * 3600
    private static let frame = 1024.0 / 24_000
    private var controller: RenderController?

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        if LiveService.modelsDirectory != nil { await LiveService.killLeftovers() }
    }

    private static var samplePath: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("core/testdata/xiyouji-100k.txt")
    }

    /// 输出目录：AW_ACCEPTANCE_OUT（脚本指定，留着成品）或临时目录。
    private func outputDirectory() throws -> URL {
        let env = ProcessInfo.processInfo.environment["AW_ACCEPTANCE_OUT"].flatMap { $0.isEmpty ? nil : $0 }
        let url = env.map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? FileManager.default.temporaryDirectory.appendingPathComponent("aw-m1-acceptance-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testImportRenderExportWholeBook() async throws {
        guard ProcessInfo.processInfo.environment["AW_ACCEPTANCE"] == "1" else {
            throw XCTSkip("M1 验收只在 AW_ACCEPTANCE=1 时跑（scripts/m1-acceptance.sh）")
        }
        // 要求跑验收却找不到模型：算失败，不能 XCTSkip（脚本会把跳过当成假通过）
        guard LiveService.modelsDirectory != nil else {
            return XCTFail("AW_ACCEPTANCE=1 但没有 AW_MODELS_DIR，验收没有跑")
        }
        _ = try LiveService.requireModels()
        await LiveService.killLeftovers()
        let out = try outputDirectory()
        let settings = AppSettings(defaults: UserDefaults(suiteName: "org.audiowright.acceptance") ?? .standard, persist: false)

        // 1. 导入
        let importStart = Date()
        let importer = ImportStore(projectsDirectory: out.appendingPathComponent("projects", isDirectory: true))
        await importer.open(Self.samplePath)
        XCTAssertEqual(importer.phase, .ready)
        let created = await importer.create()
        let summary = try XCTUnwrap(created, "建项目失败：\(importer.phase)")
        let store = try await ProjectStore.open(url: URL(fileURLWithPath: summary.path, isDirectory: true))
        let importWall = Date().timeIntervalSince(importStart)
        let narrated = store.chapters.filter(\.narrate)
        print("M1-INFO 导入：\(summary.chapterCount) 章（朗读 \(narrated.count)），\(summary.segmentCount) 句，\(summary.charCount) 字，\(String(format: "%.2f", importWall)) s")

        // 2. 全书渲染
        let config = settings.serviceConfig
        let client = InferenceClient(config: { config })
        let renderer = RenderController(store: store, engine: XpcTtsEngine(client: client), profile: settings.renderProfile)
        controller = renderer
        let started = await renderer.start()
        XCTAssertTrue(started, renderer.lastError ?? "")
        let renderStart = Date()
        await renderer.enqueueBook()
        var firstPassFailed = try await waitRendered(store, renderer)
        guard firstPassFailed != UInt32.max else { return }
        var retried = 0
        if firstPassFailed > 0 {
            // 像用户点“重试”一样把失败句重做一轮
            let failed = try await failedSegments(store)
            retried = failed.count
            for id in failed { await renderer.regenerate(id) }
            firstPassFailed = try await waitRendered(store, renderer)
        }
        let renderWall = Date().timeIntervalSince(renderStart)
        await renderer.shutdown()
        controller = nil
        await store.refreshAllStatuses()
        let book = try XCTUnwrap(store.bookStatus)
        XCTAssertEqual(book.failed, 0, "失败句")
        XCTAssertEqual(book.ready, book.total, "全书就绪")

        // 3. 时间线
        let project = store.project
        let ids = narrated.map(\.id)
        let timelines = try await Task.detached { try ids.map { try project.chapterTimeline(chapterId: $0) } }.value
        XCTAssertTrue(timelines.allSatisfy(\.complete))
        let expected = timelines.map { Double($0.durationMs) / 1000 }
        let audible = zip(narrated, expected).filter { $0.1 > 0 }

        // 4. 导出整本 M4B
        let exporter = ExportController(store: store, directory: out.appendingPathComponent("export", isDirectory: true))
        exporter.split = .wholeBook
        exporter.srt = true
        let exportStart = Date()
        exporter.start()
        try await waitUntil("导出结束", timeout: 3600) { !exporter.isRunning }
        let exportWall = Date().timeIntervalSince(exportStart)
        guard case .finished(let files) = exporter.phase else { return XCTFail("导出失败：\(exporter.phase)") }
        XCTAssertEqual(files.count, 1)
        let file = try XCTUnwrap(files.first)

        // 5. AVAsset 核对
        let asset = AVURLAsset(url: URL(fileURLWithPath: file.path))
        let duration = try await asset.load(.duration).seconds
        let total = expected.reduce(0, +)
        XCTAssertEqual(duration, total, accuracy: Self.frame * Double(audible.count), "整本时长 = 时间线之和（< 1 帧/章）")
        let groups = try await chapterGroups(asset)
        XCTAssertEqual(groups.count, audible.count, "章节数")
        var start = 0.0
        for (i, group) in groups.enumerated() where i < audible.count {
            XCTAssertEqual(group.timeRange.start.seconds, start, accuracy: Self.frame * Double(i + 1), "第 \(i + 1) 章起点")
            start += audible[i].1
        }
        let size = (try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int64) ?? 0
        print(String(format: "M1-METRIC acceptance 导入 %.1f s，渲染 %.1f s（%@），导出 %.1f s，音频 %.1f s（时间线之和 %.1f s），%d 章，%u 句，失败句 %u（首轮后重试 %d 句），M4B %.1f MB",
                     importWall, renderWall, settings.renderProfile.summary, exportWall, duration, total, groups.count,
                     book.total, book.failed, retried, Double(size) / 1_048_576))
        print("M1-INFO 输出：\(file.path)")
    }

    /// 等到全书每句都就绪或最终失败（渲染中 0），返回最终失败句数。引擎不可用就失败。
    private func waitRendered(_ store: ProjectStore, _ renderer: RenderController) async throws -> UInt32 {
        let deadline = Date().addingTimeInterval(Self.renderTimeout)
        var lastLog = Date.distantPast
        while Date() < deadline {
            switch renderer.state {
            case .engineUnavailable(let message), .storageUnavailable(let message):
                XCTFail("渲染暂停：\(message)")
                return UInt32.max
            default: break
            }
            await store.refreshAllStatuses()
            if let s = store.bookStatus, s.total > 0 {
                if Date().timeIntervalSince(lastLog) > 60 {
                    lastLog = Date()
                    print("M1-PROGRESS \(Date()) 就绪 \(s.ready)/\(s.total) 失败 \(s.failed) 合成中 \(s.rendering)")
                }
                if s.ready + s.failed == s.total && s.rendering == 0 { return s.failed }
            }
            try await Task.sleep(for: .seconds(10))
        }
        XCTFail("\(Self.renderTimeout) 秒内没有渲染完")
        return UInt32.max
    }

    private func failedSegments(_ store: ProjectStore) async throws -> [Int64] {
        let project = store.project
        let ids = store.chapters.filter(\.narrate).map(\.id)
        return try await Task.detached {
            try ids.flatMap { id in
                try project.segments(chapterId: id, offset: 0, limit: UInt32.max).filter { $0.status == .failed }.map(\.id)
            }
        }.value
    }

    private func chapterGroups(_ asset: AVURLAsset) async throws -> [AVTimedMetadataGroup] {
        let locales = try await asset.load(.availableChapterLocales)
        let locale = locales.first ?? Locale(identifier: "und")
        return try await asset.loadChapterMetadataGroups(withTitleLocale: locale, containingItemsWithCommonKeys: [.commonKeyTitle])
    }
}
