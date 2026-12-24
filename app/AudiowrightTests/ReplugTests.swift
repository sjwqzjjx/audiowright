// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 外置盘被拔掉又接回：点“重试”要能接着做，不用退出 App。
@MainActor
final class ReplugTests: XCTestCase {
    private var disk: SmallDisk!
    private var model: AppModel!
    private let engine = FakeEngine(delay: .milliseconds(100))
    private let suite = "replug-\(UUID().uuidString)"

    override func setUp() async throws {
        disk = try SmallDisk(megabytes: 40)
        let settings = AppSettings(defaults: UserDefaults(suiteName: suite)!, persist: false)
        let recents = FileManager.default.temporaryDirectory.appendingPathComponent("\(suite).json")
        let engine = engine
        model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: recents), client: nil,
                         configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
    }

    override func tearDown() async throws {
        await model.closeProject()
        model = nil
        try await disk.eject()
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: FileManager.default.temporaryDirectory.appendingPathComponent("\(suite).json"))
    }

    private func createProject() async throws -> URL {
        let source = disk.url.appendingPathComponent("书.txt")
        try TestBooks.big(chapters: 2, sentences: 60).write(to: source, atomically: true, encoding: .utf8)
        let url = disk.url.appendingPathComponent("书.awproj")
        let session = try ImportSession.open(path: source.path)
        _ = try await session.createProject(dest: url.path, options: ProjectCreateOptions(structure: .flat, language: nil),
                                            listener: SilentProgress(), cancel: CancelToken())
        return url
    }

    func testRetryAfterReplugReopensTheProjectAndGoesOn() async throws {
        await model.open(url: try await createProject())
        await model.renderer?.renderCurrentChapter()
        let chapter = try XCTUnwrap(model.project?.chapters.last?.id)
        await model.selectChapter(chapter)
        try await waitUntil("开始合成") { self.engine.callCount > 3 }
        try disk.unplug()
        try await waitUntil("提示存放位置不可用") {
            if case .storageUnavailable = self.model.renderer?.state { true } else { false }
        }

        // 还没接回：保留工程和提示
        await model.retryRendering()
        XCTAssertNotNil(model.project)
        XCTAssertTrue(model.banner?.contains("外置盘") == true, model.banner ?? "nil")

        try disk.replug()
        let before = engine.callCount
        await model.retryRendering()
        XCTAssertNil(model.banner)
        let store = try XCTUnwrap(model.project)
        XCTAssertEqual(store.selectedChapterID, chapter)
        try await waitUntil("接着合成") { self.engine.callCount > before + 3 }
        let last = try XCTUnwrap(store.segments.last)
        let edited = await store.updateText(last.id, "接回后改的一句。")
        XCTAssertTrue(edited, store.banner ?? "")
    }

    /// 导入后还没开始合成的书，重开后仍然停着。
    func testReplugKeepsPausedAfterImport() async throws {
        await model.open(url: try await createProject())
        await model.renderer?.renderCurrentChapter()
        try await waitUntil("开始合成") { self.engine.callCount > 3 }
        try disk.unplug()
        try await waitUntil("提示存放位置不可用") {
            if case .storageUnavailable = self.model.renderer?.state { true } else { false }
        }
        let failed = try XCTUnwrap(model.renderer?.state)
        model.renderer?.pauseAfterImport()
        model.renderer?.state = failed
        try disk.replug()
        await model.retryRendering()
        XCTAssertNotNil(model.project)
        XCTAssertEqual(model.renderer?.pausedAfterImport, true)
        XCTAssertEqual(model.renderer?.state, .paused)
    }

    /// 等审核的选角重开后仍然等审核，不会提前整书合成。
    func testReplugKeepsWaitingForCastingReview() async throws {
        await model.open(url: try await createProject())
        await model.renderer?.renderCurrentChapter()
        try await waitUntil("开始合成") { self.engine.callCount > 3 }
        model.awaitingCastingApply = true
        try disk.unplug()
        try await waitUntil("提示存放位置不可用") {
            if case .storageUnavailable = self.model.renderer?.state { true } else { false }
        }
        try disk.replug()
        await model.retryRendering()
        XCTAssertNotNil(model.project)
        XCTAssertTrue(model.awaitingCastingApply)
        XCTAssertEqual(model.renderer?.castingBlocksRendering, true)
    }
}
