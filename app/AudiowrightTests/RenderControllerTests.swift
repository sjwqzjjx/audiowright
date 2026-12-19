// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class RenderControllerTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?
    private let profile = RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2)

    override func setUp() async throws { tmp = try TempDir("aw-render-ctl") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private func make(_ text: String, engine: FakeEngine, structure: ProjectStructure = .flat) async throws
        -> (ProjectStore, RenderController) {
        let store = try await ProjectStore.open(url: try await tmp.createProject(text, structure: structure))
        let c = RenderController(store: store, engine: engine, profile: profile)
        controller = c
        let started = await c.start()
        XCTAssertTrue(started, c.lastError ?? "")
        return (store, c)
    }

    func testEnqueueChapterRendersAll() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 2, sentences: 6), engine: engine)
        await c.enqueueChapter(try XCTUnwrap(store.selectedChapterID))
        try await waitUntil("本章全部合成") { store.segments.allSatisfy { $0.status == .ready } }
        try await waitUntil("进度计数") { c.ready >= UInt32(store.segments.count) }
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitUntil("章状态") { store.chapterStatus[chapter]?.ready == UInt32(store.segments.count) }
        XCTAssertTrue(engine.requests.allSatisfy { $0.voiceId == VoiceCatalog.defaultID })
    }

    func testFailureShowsReason() async throws {
        let engine = FakeEngine(failMarker: "这一句会失败")
        let (store, _) = try await make(TestBooks.big(chapters: 1, sentences: 5, failMarker: "这一句会失败"), engine: engine)
        let bad = try XCTUnwrap(store.segments.first { $0.textRaw.contains("这一句会失败") })
        try await waitUntil("失败原因", timeout: 30) { store.failureReasons[bad.id] != nil }
        XCTAssertEqual(store.segment(bad.id)?.status, .failed)
        XCTAssertTrue(store.failureReasons[bad.id]?.contains("测试失败") ?? false)
    }

    func testRegenerateFailedSegment() async throws {
        let engine = FakeEngine(failMarker: "这一句会失败")
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 5, failMarker: "这一句会失败"), engine: engine)
        let bad = try XCTUnwrap(store.segments.first { $0.textRaw.contains("这一句会失败") })
        try await waitUntil("先失败", timeout: 30) { store.segment(bad.id)?.status == .failed }
        engine.setFailMarker(nil)
        await c.regenerate(bad.id)
        try await waitUntil("重试成功", timeout: 30) { store.segment(bad.id)?.status == .ready }
        XCTAssertNil(store.failureReasons[bad.id])
    }

    func testPauseStopsNewWork() async throws {
        let engine = FakeEngine(delay: .milliseconds(80))
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 60), engine: engine)
        try await waitUntil("开始合成") { engine.callCount > 0 }
        c.pause()
        XCTAssertEqual(c.state, .paused)
        try await Task.sleep(for: .milliseconds(200))
        let calls = engine.callCount
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, calls, "暂停后还在提交新句")
        c.resume()
        try await waitUntil("继续后有新提交") { engine.callCount > calls }
    }

    func testRestartWithNewVoiceDoesNotThrowBusy() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("第一轮合成完") { store.segments.allSatisfy { $0.status == .ready } }
        let ok = await c.changeVoice("qwen3:ryan")
        XCTAssertTrue(ok)
        try await waitUntil("换声音后重新合成") { engine.requests.contains { $0.voiceId == "qwen3:ryan" } }
        try await waitUntil("再次全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
    }

    func testVolumeSummaries() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.small, engine: engine, structure: .volumes)
        c.queueVisible = true
        await c.enqueueBook()
        try await waitUntil("队列按卷汇总") { c.volumeSummaries.count == 2 }
        try await waitUntil("全书合成完") { (store.bookStatus?.ready ?? 0) == (store.bookStatus?.total ?? 1) }
    }

    func testEngineUnavailableSurvivesEnqueueAndRetryResumes() async throws {
        let engine = FakeEngine()
        engine.setUnavailable(true)
        let (store, c) = try await make(TestBooks.big(chapters: 2, sentences: 4), engine: engine)
        try await waitUntil("进入引擎不可用") { if case .engineUnavailable = c.state { true } else { false } }
        await c.enqueueBook()
        guard case .engineUnavailable = c.state else { return XCTFail("入队把引擎不可用覆盖成了 \(c.state)") }
        engine.setUnavailable(false)
        await c.retryConnection()
        XCTAssertNotEqual(c.state, .stopped)
        try await waitUntil("重试后合成完") { store.segments.allSatisfy { $0.status == .ready } }
    }

    func testQueueIsOnlyQueriedWhenDrawerVisible() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.small, engine: engine, structure: .volumes)
        await c.enqueueBook()
        try await waitUntil("全书合成完") { (store.bookStatus?.ready ?? 0) == (store.bookStatus?.total ?? 1) }
        XCTAssertEqual(c.queueQueryCount, 0, "抽屉没打开也在查队列")
        c.queueVisible = true
        try await waitUntil("打开抽屉后读到队列") { c.volumeSummaries.count == 2 }
    }

    /// 跨段 I-1：项目关着时档位变了，再打开时旧档位合成的句子要标过时、按新档位重做。
    func testProfileChangedWhileClosedMarksStaleOnStart() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("旧档位合成完") { store.segments.allSatisfy { $0.status == .ready } }
        let firstPass = engine.callCount
        await c.shutdown()
        controller = nil

        let reopened = try await ProjectStore.open(url: store.url)
        let bigger = RenderProfile(modelID: .qwen3CustomVoice1_7B, lanes: 1)
        let c2 = RenderController(store: reopened, engine: engine, profile: bigger)
        controller = c2
        let started = await c2.start()
        XCTAssertTrue(started, c2.lastError ?? "")
        try await waitUntil("按新档位重做") { engine.callCount >= firstPass * 2 }
        try await waitUntil("再次全部就绪") { reopened.segments.allSatisfy { $0.status == .ready } }
    }

    /// 档位没变时重新打开不应重做任何句子。
    func testSameProfileOnReopenKeepsReadySegments() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("合成完") { store.segments.allSatisfy { $0.status == .ready } }
        let firstPass = engine.callCount
        await c.shutdown()
        controller = nil

        let reopened = try await ProjectStore.open(url: store.url)
        let c2 = RenderController(store: reopened, engine: engine, profile: profile)
        controller = c2
        let started = await c2.start()
        XCTAssertTrue(started, c2.lastError ?? "")
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, firstPass, "档位没变却重做了")
        XCTAssertTrue(reopened.segments.allSatisfy { $0.status == .ready })
    }

    /// 跨段 I-2：缓存目录不可写（外置盘只读 / 断开）时不白跑每句 3 次，暂停并显示中文提示，“重试”后继续。
    func testUnwritableStoragePausesWithChineseMessage() async throws {
        let engine = FakeEngine()
        let url = try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 6))
        let audio = url.appendingPathComponent("cache/audio", isDirectory: true)
        try FileManager.default.createDirectory(at: audio, withIntermediateDirectories: true)
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: audio.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: audio.path) }
        let store = try await ProjectStore.open(url: url)
        let c = RenderController(store: store, engine: engine, profile: profile)
        controller = c
        let started = await c.start()
        XCTAssertTrue(started, c.lastError ?? "")
        try await waitUntil("存放位置不可用") { if case .storageUnavailable = c.state { true } else { false } }
        guard case .storageUnavailable(let message) = c.state else { return XCTFail("\(c.state)") }
        XCTAssertTrue(message.contains("存放位置不可用"), message)
        XCTAssertFalse(message.contains("os error"), message)
        XCTAssertTrue(c.needsRetry)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertLessThanOrEqual(engine.callCount, profile.lanes, "写缓存失败后还在合成")
        XCTAssertFalse(store.segments.contains { $0.status == .failed })

        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: audio.path)
        await c.retryConnection()
        try await waitUntil("重试后合成完") { store.segments.allSatisfy { $0.status == .ready } }
    }
}
