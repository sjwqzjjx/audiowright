// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class ImportStoreTests: XCTestCase {
    private var tmp: TempDir!
    private var projects: URL { tmp.url.appendingPathComponent("projects") }

    override func setUp() async throws { tmp = try TempDir("aw-import-store") }
    override func tearDown() async throws { tmp = nil }

    private func openedStore(_ text: String = TestBooks.small, name: String = "书.txt") async throws -> ImportStore {
        let store = ImportStore(projectsDirectory: projects)
        await store.open(try tmp.write(text, name: name))
        return store
    }

    func testOpenTxtBuildsPreview() async throws {
        let store = try await openedStore()
        XCTAssertEqual(store.phase, .ready)
        XCTAssertEqual(store.step, 1)
        XCTAssertEqual(store.structure, .volumes)
        XCTAssertEqual(store.preview?.chapterCount, 3)
        XCTAssertEqual(store.language, "zh")
        XCTAssertEqual(store.narratedChapterCount, 3)
    }

    func testOpenUnsupportedFails() async throws {
        let store = try await openedStore("%PDF-1.4", name: "书.pdf")
        guard case .failed(let message) = store.phase else { return XCTFail("应失败：\(store.phase)") }
        XCTAssertFalse(message.isEmpty)
        XCTAssertEqual(store.step, 0)
    }

    func testMergeAndNarrate() async throws {
        let store = try await openedStore()
        let second = try XCTUnwrap(store.preview?.nodes.first { $0.title.contains("第二章") })
        await store.merge(second.id)
        XCTAssertEqual(store.preview?.chapterCount, 2)
        let first = try XCTUnwrap(store.preview?.nodes.first { $0.kind == .chapter })
        await store.setNarrate([first.id], false)
        XCTAssertEqual(store.narratedChapterCount, 1)
        XCTAssertNil(store.editError)
    }

    func testInvalidEditSetsError() async throws {
        let store = try await openedStore()
        let volume = try XCTUnwrap(store.preview?.nodes.first { $0.kind == .volume })
        let before = store.preview
        await store.merge(volume.id)
        XCTAssertNotNil(store.editError)
        XCTAssertEqual(store.preview, before)
    }

    func testCreateReportsProgressAndSavesVoice() async throws {
        let store = try await openedStore()
        store.voiceID = "qwen3:ryan"
        let created = await store.create()
        let summary = try XCTUnwrap(created)
        XCTAssertEqual(store.phase, .done(summary))
        XCTAssertEqual(store.progress.done, store.progress.total)
        XCTAssertGreaterThan(store.progress.total, 0)
        let project = try Project.open(path: summary.path)
        XCTAssertEqual(try project.defaultVoiceId(), "qwen3:ryan")
        XCTAssertEqual(URL(fileURLWithPath: summary.path).deletingLastPathComponent().standardizedFileURL,
                       projects.standardizedFileURL)
    }

    func testDestinationAvoidsExistingName() async throws {
        let store = try await openedStore()
        let title = try XCTUnwrap(store.preview?.title)
        try FileManager.default.createDirectory(at: projects.appendingPathComponent("\(title).awproj"),
                                                withIntermediateDirectories: true)
        XCTAssertEqual(store.destinationURL.lastPathComponent, "\(title) 2.awproj")
    }

    func testCancelCreateLeavesNothing() async throws {
        let store = try await openedStore(TestBooks.big(chapters: 30, sentences: 400))
        let dest = store.destinationURL
        let task = Task { await store.create() }
        try await waitUntil("开始建项目") { store.phase == .creating }
        store.cancel()
        _ = await task.value
        switch store.phase {
        case .cancelled:
            XCTAssertFalse(FileManager.default.fileExists(atPath: dest.path), "取消后留下了半成品")
            XCTAssertEqual(store.step, 2)
        case .done: break  // 机器太快，取消前已经建完
        default: XCTFail("意外状态：\(store.phase)")
        }
    }
}
