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

    /// 第一章已有缓存，第二章未加载。云端暂停不能挡住缓存和后面可以本机合成的句子。
    func testCloudPauseSkipsOnlyUncachedCloudAndContinuesLocalPreview() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 2, sentences: 4)))
        let renderer = RenderController(store: store, engine: FakeEngine(),
                                        profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let plan = try store.project.previewPlan()
        let cloud = try XCTUnwrap(VoiceCatalog.cloud.first?.id)
        let other = plan[1].segmentIds
        await store.setVoiceOverride(other[0], cloud)
        await store.setVoiceOverride(other[1], VoiceCatalog.defaultID)
        _ = await renderer.start()
        await renderer.renderCurrentChapter()
        try await waitUntil("第一章已缓存") { store.segments.allSatisfy { $0.status == .ready } }
        // 让第一章在界面上解析为云端声音，保留真实缓存文件。
        store.voiceID = cloud
        renderer.handle([.cloudPaused(reason: .rateLimited, detail: "测试", limitedRequests: 3)])
        var played: [String] = []
        let player = PreviewPlayer { played.append($0.path) }
        player.pollInterval = .milliseconds(20)
        await player.start(store: store, renderer: renderer)
        try await waitUntil("跳过未缓存的云端句并播完本机句", timeout: 5) { !player.isActive }
        XCTAssertEqual(player.cloudSkipped, 1)
        XCTAssertEqual(player.castingSkipped, 0)
        XCTAssertTrue(player.castingSkipNotice?.contains("云端已暂停") == true)
        let expected = try (plan[0].segmentIds + [other[1]]).map {
            try XCTUnwrap(store.project.segmentAudioPath(segmentId: $0))
        }
        XCTAssertEqual(played, expected)
        XCTAssertNil(player.error)
        await renderer.shutdown()
    }

    /// 用不启动引擎的控制器注入状态变化，确保第一轮查询之后仍会复查阻塞原因。
    func testCloudPauseWhileWaitingDoesNotWaitForTimeout() async throws {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 4)))
        let renderer = RenderController(store: store, engine: FakeEngine(),
                                        profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        renderer.state = .running
        store.voiceID = try XCTUnwrap(VoiceCatalog.cloud.first?.id)
        let player = PreviewPlayer { _ in XCTFail("没有缓存不应播放") }
        player.pollInterval = .milliseconds(20)
        await player.start(store: store, renderer: renderer)
        try await waitUntil("已开始等第一句") { player.isWaiting }
        renderer.handle([.cloudPaused(reason: .unavailable, detail: "测试", limitedRequests: 0), .idle])
        try await waitUntil("云端暂停后结束等待", timeout: 3) { !player.isActive }
        XCTAssertFalse(player.isWaiting)
        XCTAssertEqual(player.cloudSkipped, 2)
        XCTAssertEqual(player.castingSkipped, 0)
        player.stop()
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
