// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 跨段 I-4：设置 → 存放位置 → 清理缓存：先算占用和可回收大小，确认后后台清理，显示回收了多少。
@MainActor
final class CacheCleanupTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-cache-clean") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    func testMeasureConfirmCleanReportsReclaimed() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 3)))
        let c = RenderController(store: store, engine: FakeEngine(), profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        controller = c
        _ = await c.start()
        try await waitUntil("合成完") { store.segments.allSatisfy { $0.status == .ready } }
        // 一个孤儿文件（旧版本），1000 字节
        let orphan = store.url.appendingPathComponent("cache/audio/ef/\(String(repeating: "ef", count: 32)).wav")
        try FileManager.default.createDirectory(at: orphan.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(count: 1000).write(to: orphan)

        let cleanup = CacheCleanup()
        await cleanup.measure(store: store)
        guard case .measured(let usage) = cleanup.phase else { return XCTFail("\(cleanup.phase)") }
        XCTAssertEqual(usage.reclaimableBytes, 1000)
        XCTAssertGreaterThan(usage.totalBytes, 1000)

        cleanup.askConfirm()
        XCTAssertTrue(cleanup.confirming)
        await cleanup.clean(store: store, renderer: c)
        guard case .cleaned(let bytes, let files, let after) = cleanup.phase else { return XCTFail("\(cleanup.phase)") }
        XCTAssertEqual(bytes, 1000)
        XCTAssertEqual(files, 1)
        XCTAssertEqual(after.reclaimableBytes, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: orphan.path))
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready }, "清理不该影响已合成的句子")
        XCTAssertTrue(CacheCleanup.summary(cleanup.phase).contains("已回收"), CacheCleanup.summary(cleanup.phase))
    }

    func testCleanWithoutRendererExplains() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 2)))
        let cleanup = CacheCleanup()
        await cleanup.clean(store: store, renderer: nil)
        guard case .failed(let message) = cleanup.phase else { return XCTFail("\(cleanup.phase)") }
        XCTAssertTrue(message.contains("渲染器"), message)
    }

    func testByteFormatting() {
        XCTAssertEqual(CacheCleanup.bytes(0), "0 KB")
        XCTAssertEqual(CacheCleanup.bytes(1000), "1 KB")
        XCTAssertEqual(CacheCleanup.bytes(5 * 1_048_576), "5.0 MB")
        XCTAssertEqual(CacheCleanup.bytes(3 * 1_073_741_824 / 2), "1.5 GB")
    }
}
