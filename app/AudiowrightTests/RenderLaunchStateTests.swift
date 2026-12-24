// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 渲染器启动时就带上暂停状态（手动暂停、回听占用、云端暂停），没有先派发再补停的空档；
/// 自动继续只恢复本机；内部重启等在飞的云端请求做完，关闭项目不等。
@MainActor
final class RenderLaunchStateTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?
    private let profile = RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2)

    override func setUp() async throws { tmp = try TempDir("aw-render-launch") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private func make(_ text: String, engine: FakeEngine) async throws -> (ProjectStore, RenderController) {
        let store = try await ProjectStore.open(url: try await tmp.createProject(text))
        let c = RenderController(store: store, engine: engine, profile: profile)
        controller = c
        let started = await c.start()
        await c.renderCurrentChapter()
        XCTAssertTrue(started, c.lastError ?? "")
        return (store, c)
    }

    /// 云端暂停在启动时交给核心；回听结束的自动继续只恢复本机；用户点“继续”后新渲染器不再带云端暂停。
    func testCloudPauseIsCarriedIntoLaunchAndKeptByAutoResume() async throws {
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: FakeEngine())
        try await waitUntil("开始合成") { c.state == .running || c.state == .idle }
        await c.restart()
        XCTAssertEqual(c.lastLaunchPause?.cloudPaused, false, "没有云端暂停时不应带上")
        c.handle([.cloudPaused(reason: .unavailable, detail: "测试", limitedRequests: 0)])
        let first = try XCTUnwrap(store.segments.first { $0.kind != .heading }).id
        _ = try store.project.insertParagraph(before: first, text: "又一段。")
        _ = await c.replayEdit(revision: try store.project.editStatus().revision, redo: false)
        XCTAssertEqual(c.lastLaunchPause?.cloudPaused, true, "撤销重启时核心应在启动时就停着云端")
        XCTAssertEqual(c.lastLaunchPause?.paused, false, "云端暂停不应连本机一起停")
        await c.beginReadbackHold(drainTimeout: .seconds(5))
        c.endReadbackHold()
        XCTAssertEqual(c.localResumeCount, 1, "回听结束的自动继续应只恢复本机")
        XCTAssertEqual(c.state, .running)
        XCTAssertNotNil(c.cloudPausedMessage)
        c.resume()
        XCTAssertNil(c.cloudPausedMessage)
        await c.restart()
        XCTAssertEqual(c.lastLaunchPause?.cloudPaused, false, "用户继续之后不再带云端暂停")
    }

    /// 8 GB 档回听期间内部重启：新渲染器启动时就暂停，不会先拉起 TTS；回听结束后才继续。
    func testInternalRestartDuringReadbackStartsPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(60))
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("开始合成") { engine.callCount > 0 }
        await c.beginReadbackHold(drainTimeout: .seconds(5))
        let calls = engine.callCount
        await c.restart()
        XCTAssertEqual(c.lastLaunchPause?.paused, true, "回听占用时应带暂停启动")
        XCTAssertEqual(c.state, .paused)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(engine.callCount, calls, "回听期间重启后不应合成")
        c.endReadbackHold()
        XCTAssertEqual(c.state, .running)
        try await waitUntil("回听结束后继续合成") { engine.callCount > calls }
    }

    /// 手动暂停后内部重启：启动时就停着，不先合成再补停。
    func testInternalRestartAfterManualPauseStartsPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(60))
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("开始合成") { engine.callCount > 0 }
        c.pause()
        try await Task.sleep(for: .milliseconds(200))
        let calls = engine.callCount
        await c.restart()
        XCTAssertEqual(c.lastLaunchPause?.paused, true)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(engine.callCount, calls, "手动暂停后重启不应合成")
        XCTAssertEqual(c.state, .paused)
        c.resume()
        try await waitUntil("继续后合成") { engine.callCount > calls }
    }

    /// 内部重启等在飞的云端请求做完再停；关闭项目直接停。等不到时提示按已发出计入。
    func testInternalRestartSettlesCloudButCloseDoesNot() async throws {
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: FakeEngine())
        await c.restart()
        XCTAssertEqual(c.settlingStopCount, 1)
        await c.shutdown()
        controller = nil
        XCTAssertEqual(c.settlingStopCount, 1, "关闭项目不应等云端")
        let notice = RenderController.abandonedCloudNotice(2)
        XCTAssertTrue(notice.contains("已按已发出计入 2 句"), notice)
    }

    /// 回听开始时的等待：所在任务取消后立即退出，不空转读库。
    func testDrainStopsWhenTaskCancelled() async throws {
        let engine = FakeEngine(delay: .seconds(3))
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        await c.enqueueChapter(try XCTUnwrap(store.selectedChapterID))
        try await waitUntil("开始合成") { engine.callCount > 0 }
        c.pause()
        let began = ContinuousClock.now
        let waiting = Task { await c.drainInFlight(timeout: .seconds(10), timeoutNote: "test") }
        try await Task.sleep(for: .milliseconds(150))
        waiting.cancel()
        let drained = await waiting.value
        XCTAssertFalse(drained)
        XCTAssertLessThan(ContinuousClock.now - began, .milliseconds(1_500), "取消后还在等")
    }
}
