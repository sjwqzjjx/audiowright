// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 导出控制器：默认拆分、255 章上限、空范围、未就绪报错列表、整本导出、取消。真 Rust 核心 + 假引擎。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class ExportControllerTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-export-ctl") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private func open(_ text: String, structure: ProjectStructure = .flat) async throws -> ProjectStore {
        try await ProjectStore.open(url: try await tmp.createProject(text, structure: structure))
    }

    private var outDir: URL { tmp.url.appendingPathComponent("out", isDirectory: true) }

    /// 用假引擎把全书合成完。
    private func render(_ store: ProjectStore) async throws {
        let c = RenderController(store: store, engine: FakeEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        _ = await c.start()
        await c.enqueueBook()
        try await waitUntil("全书合成完", timeout: 60) {
            Task { await store.refreshAllStatuses() }
            return store.bookStatus.map { $0.ready == $0.total && $0.total > 0 } ?? false
        }
    }

    private func waitDone(_ e: ExportController) async throws {
        try await waitUntil("导出结束", timeout: 60) {
            if case .running = e.phase { return false }
            return true
        }
    }

    func testDefaultsFollowStructure() async throws {
        let volumes = try await open(TestBooks.small, structure: .volumes)
        let e = ExportController(store: volumes, directory: outDir)
        XCTAssertTrue(e.hasVolumes)
        XCTAssertEqual(e.split, .perVolume)
        XCTAssertEqual(e.splits, [.perVolume, .wholeBook, .perChapter])
        XCTAssertEqual(e.selectedVolumes, Set(volumes.volumes.map(\.id)))
        XCTAssertEqual(e.bitrate, 64)
        XCTAssertEqual(e.fileCount, 2)
        XCTAssertEqual(e.chapterCount, 3)

        let other = try TempDir("aw-export-ctl-flat")
        let flat = try await ProjectStore.open(url: try await other.createProject(TestBooks.big(chapters: 2, sentences: 2)))
        let f = ExportController(store: flat, directory: outDir)
        XCTAssertFalse(f.hasVolumes)
        XCTAssertEqual(f.split, .wholeBook)
        XCTAssertEqual(f.splits, [.wholeBook, .perChapter])
        XCTAssertEqual(f.fileCount, 1)
        f.split = .perChapter
        XCTAssertEqual(f.fileCount, 2)
    }

    func testChapterLimitDetection() async throws {
        let text = (1...300).map { "第\($0)章 标题\($0)\n第\($0)章的一句话。" }.joined(separator: "\n") + "\n"
        let store = try await open(text)
        XCTAssertEqual(store.chapters.count, 300)
        let e = ExportController(store: store, directory: outDir)
        e.split = .wholeBook
        XCTAssertTrue(e.exceedsChapterLimit)
        XCTAssertFalse(e.canStart)
        XCTAssertEqual(e.suggestedSplit, .perChapter, "没有卷的书建议每章一个")
        XCTAssertTrue(e.startHint?.contains("255") ?? false)
        e.split = .perChapter
        XCTAssertFalse(e.exceedsChapterLimit)
        XCTAssertTrue(e.canStart)
    }

    func testEmptyRangeCannotStart() async throws {
        let store = try await open(TestBooks.small, structure: .volumes)
        let e = ExportController(store: store, directory: outDir)
        e.selectedVolumes = []
        XCTAssertEqual(e.chapterCount, 0)
        XCTAssertFalse(e.canStart)
        XCTAssertNotNil(e.startHint)
        e.start()
        XCTAssertEqual(e.phase, .form, "不能开始时 start 什么也不做")
    }

    func testNotReadyListsSegments() async throws {
        let store = try await open(TestBooks.big(chapters: 1, sentences: 4))
        let e = ExportController(store: store, directory: outDir)
        e.start()
        try await waitDone(e)
        guard case .failed(let failure) = e.phase else { return XCTFail("应报未就绪：\(e.phase)") }
        XCTAssertEqual(failure.unreadyTotal, 5, "标题 + 4 句")
        XCTAssertEqual(failure.unready.count, 5)
        XCTAssertEqual(failure.unready.first?.segmentIndex, 1)
        XCTAssertFalse(failure.message.isEmpty)
        e.backToForm()
        XCTAssertEqual(e.phase, .form)
    }

    func testExportsWholeBookAfterRender() async throws {
        let store = try await open(TestBooks.big(chapters: 2, sentences: 3))
        try await render(store)
        let e = ExportController(store: store, directory: outDir)
        e.srt = true
        e.start()
        try await waitDone(e)
        guard case .finished(let files) = e.phase else { return XCTFail("应导出成功：\(e.phase)") }
        XCTAssertEqual(files.count, 1)
        XCTAssertTrue(files[0].path.hasSuffix(".m4b"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: files[0].path))
        XCTAssertNotNil(files[0].srtPath)
        XCTAssertEqual(e.lastProgress?.phase, .writing)
        XCTAssertEqual(e.lastProgress?.finished.count, 1)
    }

    /// 缺素材：先列出来、不写文件；用户确认后照样导出，结果里注明缺了哪条。
    func testMissingSoundAsksBeforeExporting() async throws {
        let store = try await open(TestBooks.big(chapters: 1, sentences: 3))
        try await render(store)
        let first = try XCTUnwrap(store.segments.first?.id)
        try FileManager.default.removeItem(at: TestSound.add(to: store, at: first, name: "远处的雷声"))
        let e = ExportController(store: store, directory: outDir)
        e.start()
        try await waitDone(e)
        guard case .failed(let failure) = e.phase else { return XCTFail("应先列出缺素材：\(e.phase)") }
        XCTAssertEqual(failure.mixIssues.count, 1)
        XCTAssertTrue(failure.mixIssues.first?.message.contains("远处的雷声") ?? false)
        XCTAssertTrue(failure.message.contains("还没有写任何文件"), failure.message)
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: outDir.path).isEmpty, "确认前不写文件")
        e.start(acceptMixIssues: true)
        try await waitDone(e)
        guard case .finished(let files) = e.phase else { return XCTFail("确认后应导出成功：\(e.phase)") }
        XCTAssertEqual(files.count, 1)
        XCTAssertTrue(files[0].warnings.contains { $0.contains("远处的雷声") })
    }

    func testCancelStopsExport() async throws {
        let store = try await open(TestBooks.big(chapters: 2, sentences: 3))
        try await render(store)
        let e = ExportController(store: store, directory: outDir)
        e.start()
        e.cancel()
        try await waitDone(e)
        XCTAssertEqual(e.phase, .form)
        XCTAssertEqual(e.notice, "已取消导出")
        let left = (try? FileManager.default.contentsOfDirectory(atPath: outDir.path)) ?? []
        XCTAssertTrue(left.isEmpty, "\(left)")
    }
}
