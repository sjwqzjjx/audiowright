// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class PreviewPlayerTests: XCTestCase {
    private var tmp: TempDir!

    override func setUp() async throws { tmp = try TempDir("aw-preview") }
    override func tearDown() async throws { tmp = nil }

    func testPlaysPlannedSegmentsChapterByChapterAfterPrioritising() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 2, sentences: 30)))
        let renderer = RenderController(store: store, engine: FakeEngine(delay: .milliseconds(5)),
                                        profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let started = await renderer.start()
        XCTAssertTrue(started)
        var played: [String] = []
        let player = PreviewPlayer { url in played.append(url.lastPathComponent) }
        await player.start(store: store, renderer: renderer)
        let plan = player.plan
        XCTAssertEqual(plan.count, 2)
        XCTAssertTrue(plan.allSatisfy { $0.segmentIds.count == 2 }, "单人模式每章 2 句")
        try await waitUntil("试听播完") { !player.isActive }
        XCTAssertEqual(played.count, 4)
        var expected: [String] = []
        for id in plan.flatMap(\.segmentIds) {
            let path = try await Task.detached { [p = store.project] in try p.segmentAudioPath(segmentId: id) }.value
            expected.append(URL(fileURLWithPath: try XCTUnwrap(path)).lastPathComponent)
        }
        XCTAssertEqual(played, expected)
        await renderer.shutdown()
    }

    func testStopEndsPlayback() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 10)))
        let renderer = RenderController(store: store, engine: FakeEngine(delay: .milliseconds(200)),
                                        profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let started = await renderer.start()
        XCTAssertTrue(started)
        let player = PreviewPlayer { _ in }
        await player.start(store: store, renderer: renderer)
        XCTAssertTrue(player.isActive)
        player.stop()
        XCTAssertFalse(player.isActive)
        XCTAssertNil(player.chapterIndex)
        await renderer.shutdown()
    }
}
