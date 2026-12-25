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
        await c.renderCurrentChapter()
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

    /// 选角审核期间没有受理就要说明原因，句子和引擎都不动。
    func testRegenerateDuringCastingReviewExplainsRefusal() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make("第1章 标题\n　　张三说：“你好。”\n　　夜深了。\n", engine: engine)
        try await waitUntil("先全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        // 说话人还没确认的台词，审核期间一律不受理
        let id = try XCTUnwrap(store.segments.first { !c.stableLocalSegment($0) }).id
        let calls = engine.callCount
        let before = try store.project.segment(id: id)
        c.waitForCastingReview()
        let reason = await c.regenerate(id)
        XCTAssertEqual(reason, "请在选角审核后再重新合成这句")
        XCTAssertEqual(c.lastError, reason)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(try store.project.segment(id: id), before, "没受理就不能改句子")
        XCTAssertEqual(engine.callCount, calls)

        c.finishCastingReview()
        let accepted = await c.regenerate(id)
        XCTAssertNil(accepted, "审核结束后正常受理")
        try await waitUntil("重新合成完") { engine.callCount == calls + 1 }
    }

    /// 渲染器没在跑、句子不存在时说明原因；暂停时点重新合成就是要它做，直接继续。
    func testRegenerateReportsErrorsAndResumesWhenPaused() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("先全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let id = try XCTUnwrap(store.segments.last).id
        let calls = engine.callCount
        c.pause()
        let missing = await c.regenerate(-1)
        XCTAssertNotNil(missing)
        XCTAssertEqual(c.state, .paused, "没受理的请求不能解除暂停")
        let queued = await c.regenerate(id)
        XCTAssertNil(queued)
        XCTAssertNil(c.lastError)
        try await waitUntil("不用再点继续就合成") { engine.callCount == calls + 1 }
        await c.shutdown()
        let closed = await c.regenerate(id)
        XCTAssertEqual(closed, "项目已经关闭")
    }

    /// 合成完 → 暂停 → 改角色声音 → 渲染本章：改动的句子要真的重做，不能停在“排队中”。
    func testRenderChapterAfterVoiceChangeResumesManualPause() async throws {
        let engine = FakeEngine()
        let store = try await ProjectStore.open(url: try await tmp.createProject("第1章 标题\n　　张三说：“你好。”\n　　夜深了。\n"))
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        let who = try store.project.addCharacter(name: "张三", gender: .male, age: .adult)
        _ = try store.project.setSegmentSpeaker(segmentId: line.id, characterId: who)
        _ = try store.project.setNarrationMode(mode: .multi)
        await store.reloadVoiceAndCharacters()
        let c = RenderController(store: store, engine: engine, profile: profile)
        controller = c
        _ = await c.start()
        let chapter = try XCTUnwrap(store.selectedChapterID)
        await c.enqueueChapter(chapter)
        try await waitUntil("第一轮合成完") { store.segments.allSatisfy { $0.status == .ready } }

        c.pause()
        await store.setCharacterVoice(who, "qwen3:ryan")
        c.chapterEdited(chapter)
        XCTAssertEqual(c.state, .paused, "改声音本身不解除暂停")
        await c.enqueueChapter(chapter)
        try await waitUntil("用新声音重做") { engine.requests.contains { $0.voiceId == "qwen3:ryan" } }
        try await waitUntil("再次全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
    }

    /// 有必须先处理的原因（这里是回听）时，排队不能抢着继续。
    func testEnqueueDoesNotResumeWhileReadbackHolds() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 2, sentences: 4), engine: engine)
        try await waitUntil("第一章合成完") { store.segments.allSatisfy { $0.status == .ready } }
        c.pause()
        await c.beginReadbackHold()
        let calls = engine.callCount
        await c.enqueueBook()
        XCTAssertEqual(c.state, .paused)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(engine.callCount, calls)
        c.endReadbackHold()
    }

    func testQueueLabelsFollowRendererState() {
        typealias A = QueueActivity
        XCTAssertEqual(A.rendering(state: .running, active: [], queued: [7, 8], selected: 8), [8], "句间空隙不闪回排队中")
        XCTAssertEqual(A.rendering(state: .running, active: [], queued: [7, 8], selected: 1), [7])
        XCTAssertEqual(A.rendering(state: .running, active: [8], queued: [7, 8], selected: 7), [8])
        XCTAssertEqual(A.rendering(state: .paused, active: [8], queued: [7, 8], selected: 7), [])
        XCTAssertEqual(A.waitingText(.running), "排队中")
        XCTAssertEqual(A.waitingText(.paused), "已暂停")
        XCTAssertEqual(A.waitingText(.engineUnavailable("x")), "等待重试")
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
        await c.renderCurrentChapter()
        try await waitUntil("换声音后重新合成") { engine.requests.contains { $0.voiceId == "qwen3:ryan" } }
        try await waitUntil("再次全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
    }

    func testFinishedChaptersMoveToDoneTab() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.small, engine: engine, structure: .volumes)
        c.queueList.isVisible = true
        await c.enqueueBook()
        try await waitUntil("全书合成完") { (store.bookStatus?.ready ?? 0) == (store.bookStatus?.total ?? 1) }
        let all = try store.project.queue().count
        try await waitUntil("都算进已完成") { c.queueList.doneCount == all && c.queueList.unfinishedCount == 0 }
        c.queueList.tab = .done
        try await waitUntil("已完成标签页列出这些章") { c.queueList.rows.count == all }
        XCTAssertTrue(c.queueList.rows.allSatisfy { $0.state == .done && $0.ready == $0.total })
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

    /// 云端暂停只是一条提示：本机照常渲染，状态不变成“不可用”；点“继续”清掉。本机不可用仍是全局暂停。
    func testCloudPauseKeepsLocalRenderingAndResumeClearsIt() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("开始合成") { c.state == .running || c.state == .idle }
        c.handle([.cloudPaused(reason: .rateLimited, detail: "火山引擎限流（并发超限）", limitedRequests: 3)])
        XCTAssertFalse(c.state.isUnavailable, "云端暂停不能把整体状态改成不可用")
        XCTAssertEqual(c.cloudPausedMessage,
                       CoreErrorText.cloudPause(reason: .rateLimited, detail: "火山引擎限流（并发超限）",
                                                limitedRequests: 3))
        XCTAssertFalse(c.needsRetry)
        XCTAssertTrue(RenderText.line(c, store: store).contains("云端已暂停"))
        await c.enqueueBook()
        try await waitUntil("本机句子照常合成完") { store.segments.allSatisfy { $0.status == .ready } }
        // 本机做完后核心发 Idle：云端句子还没做，不能说“队列已空”
        c.handle([.idle])
        XCTAssertEqual(c.state, .idle)
        let idleLine = RenderText.line(c, store: store)
        XCTAssertTrue(idleLine.contains("云端句子未完成"), idleLine)
        XCTAssertFalse(idleLine.contains("队列已空"), idleLine)
        c.resumeCloud()
        XCTAssertNil(c.cloudPausedMessage)
        XCTAssertFalse(RenderText.line(c, store: store).contains("云端已暂停"))

        c.handle([.engineUnavailable(message: "推理服务连接失败：x")])
        XCTAssertEqual(c.state, .engineUnavailable("推理服务连接失败：x"))
        XCTAssertNil(c.cloudPausedMessage)
    }

    /// 未加载章也按实际声音判断，单句覆盖优先于书的声音。缓存可用时不依赖合成通道。
    func testPlaybackCloudPauseUsesEffectiveVoiceAndRealCache() async throws {
        let (store, c) = try await make(TestBooks.big(chapters: 2, sentences: 4), engine: FakeEngine())
        let cached = try XCTUnwrap(store.segments.first { $0.kind == .narration })
        try await waitUntil("当前章已缓存") { store.segments.allSatisfy { $0.status == .ready } }
        let other = try XCTUnwrap(try store.project.previewPlan().last?.segmentIds)
        XCTAssertEqual(other.count, 2)
        XCTAssertNil(store.segment(other[0]))
        let cloud = try XCTUnwrap(VoiceCatalog.cloud.first?.id)
        await store.setVoiceOverride(other[0], cloud)
        await store.setVoiceOverride(other[1], VoiceCatalog.defaultID)
        c.handle([.cloudPaused(reason: .unavailable, detail: "测试", limitedRequests: 0), .idle])
        // 没加载的句子不在主线程同步读库：先给“正在读取”，后台读好后按实际声音判断
        XCTAssertEqual(c.playbackBlockedReason(other[0]), RenderController.playbackLookupPendingText)
        await c.preparePlaybackChecks(other)
        XCTAssertTrue(c.playbackBlockedReason(other[0])?.contains("云端") == true)
        XCTAssertNil(c.playbackBlockedReason(other[1]))
        let allowed = await c.warmupAllowed(other)
        XCTAssertEqual(allowed, [other[1]])

        // 只改界面读到的书声音，保留已有文件，模拟云端句已经缓存。
        store.voiceID = cloud
        XCTAssertNil(c.playbackBlockedReason(cached.id))
        XCTAssertNil(c.playbackBlockedReason(other[1]))
        c.resumeCloud()
        XCTAssertNil(c.playbackBlockedReason(other[0]))
        c.pause()
        XCTAssertNotNil(c.playbackBlockedReason(other[1]))
        XCTAssertNil(c.playbackBlockedReason(cached.id))
    }

    /// 用户手动暂停时，云端横幅的按钮只清提示，不能连本机一起放开；之后“继续渲染”会一并恢复云端。
    func testCloudResumeDoesNotOverrideManualPause() async throws {
        let engine = FakeEngine()
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("开始合成") { c.state == .running || c.state == .idle }
        c.handle([.cloudPaused(reason: .unavailable, detail: "凭据无效", limitedRequests: 0)])
        c.pause()
        XCTAssertEqual(c.cloudResumeTitle, "清除提示")
        c.resumeCloud()
        XCTAssertNil(c.cloudPausedMessage)
        XCTAssertEqual(c.state, .paused, "清云端提示把手动暂停放开了")
        c.resume()
        XCTAssertEqual(c.state, .running)
        c.handle([.cloudPaused(reason: .unavailable, detail: "凭据无效", limitedRequests: 0)])
        XCTAssertEqual(c.cloudResumeTitle, "继续")
    }

    /// 撤销 / 重做会内部重启渲染器：云端暂停、花费上限暂停都要保留，只有用户点“继续”才清。
    func testReplayEditKeepsCloudPauseAndSpendLimit() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("开始合成") { c.state == .running || c.state == .idle }
        let first = try XCTUnwrap(store.segments.first { $0.kind != .heading }).id
        _ = try store.project.insertParagraph(before: first, text: "新加的一段。")
        let revision = try store.project.editStatus().revision
        c.handle([.cloudPaused(reason: .rateLimited, detail: "限流", limitedRequests: 2),
                  .cloudSpendLimitReached(spentMicroYuan: 10, limitMicroYuan: 10, message: "到上限")])
        let paused = try XCTUnwrap(c.cloudPausedMessage)
        XCTAssertEqual(c.state, .paused)
        let launches = c.launchCount
        let ok = await c.replayEdit(revision: revision, redo: false)
        XCTAssertTrue(ok, store.banner ?? "")
        XCTAssertEqual(c.launchCount, launches + 1, "撤销应重启渲染器")
        XCTAssertEqual(c.cloudPausedMessage, paused, "撤销把云端暂停清掉了")
        XCTAssertEqual(c.spendLimitMessage, "到上限")
        XCTAssertEqual(c.spendLimitMicro, 10)
        XCTAssertEqual(c.state, .paused, "撤销后花费上限暂停被放开了")
        let calls = engine.callCount
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(engine.callCount, calls, "重启后应保持暂停")
        c.resumeAfterSpendLimit()
        XCTAssertNil(c.spendLimitMessage)
        XCTAssertNil(c.cloudPausedMessage)
        XCTAssertEqual(c.state, .running)
    }

    /// 内部重启（应用选角、切换朗读模式）同样保留；换成本机声音、改云端设置会重新判定，提示清掉。
    func testInternalRestartKeepsAlertsButUserFixClearsThem() async throws {
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 4), engine: FakeEngine())
        try await waitUntil("开始合成") { c.state == .running || c.state == .idle }
        c.handle([.cloudVoiceBlocked(segments: 3, message: "云端用不了")])
        XCTAssertEqual(c.state, .paused)
        await c.restart()
        XCTAssertEqual(c.cloudBlock?.segments, 3)
        XCTAssertEqual(c.state, .paused)
        XCTAssertTrue(c.pausedForAlert)
        await c.replaceCloudVoicesWithLocal()
        XCTAssertNil(c.cloudBlock)
        XCTAssertFalse(c.pausedForAlert)
        XCTAssertNotEqual(c.state, .paused)
    }

    /// 8 GB 档回听：暂停渲染、等在飞的句子合成完；回听结束后只恢复回听自己暂停的。
    func testReadbackHoldPausesAndResumesOnlyItsOwnPause() async throws {
        let engine = FakeEngine(delay: .milliseconds(60))
        let (_, c) = try await make(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("开始合成") { engine.callCount > 0 }
        let drained = await c.beginReadbackHold(drainTimeout: .seconds(5))
        XCTAssertTrue(drained)
        XCTAssertEqual(c.state, .paused)
        XCTAssertTrue(c.isHeldForReadback)
        XCTAssertNotNil(c.resumeBlockedReason)
        c.resume()
        XCTAssertEqual(c.state, .paused, "回听期间用户的继续不能放开合成")
        let calls = engine.callCount
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(engine.callCount, calls, "回听期间还在提交新句")
        c.endReadbackHold()
        XCTAssertFalse(c.isHeldForReadback)
        XCTAssertEqual(c.state, .running)
        try await waitUntil("回听结束后继续合成") { engine.callCount > calls }

        c.pause()
        await c.beginReadbackHold(drainTimeout: .seconds(5))
        c.endReadbackHold()
        XCTAssertEqual(c.state, .paused, "用户手动暂停不能被回听结束放开")
    }

    /// 低内存档回听开始：先暂停渲染并等在飞的合成完，再卸载空闲 TTS 进程；高内存档不暂停也不卸载。
    func testReadbackHoldUnloadsIdleWorkersAfterDrain() async throws {
        let engine = FakeEngine(delay: .milliseconds(60))
        let (store, c) = try await make(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("开始合成") { engine.callCount > 0 }
        XCTAssertNil(c.readbackHold(lowMemory: false, unloadIdle: { XCTFail("高内存档不应卸载") }))
        var seen: (RenderController.State, UInt32)?
        let project = store.project
        let hold = try XCTUnwrap(c.readbackHold(lowMemory: true) {
            let rendering = (try? project.bookRenderStatus().rendering) ?? 99
            seen = (c.state, rendering)
        })
        await hold.begin()
        XCTAssertEqual(seen?.0, .paused, "卸载前应已暂停渲染")
        XCTAssertEqual(seen?.1, 0, "卸载前应等在飞的合成结束")
        hold.end()
        XCTAssertEqual(c.state, .running)
    }

    func testReadbackPolicyOnlyPausesOnLowMemoryTier() {
        let gib: UInt64 = 1024 * 1024 * 1024
        XCTAssertTrue(ReadbackMemoryPolicy.pausesRendering(memoryLimitMB: 4096, physicalMemoryBytes: 16 * gib))
        XCTAssertTrue(ReadbackMemoryPolicy.pausesRendering(memoryLimitMB: 6000, physicalMemoryBytes: 8 * gib))
        XCTAssertFalse(ReadbackMemoryPolicy.pausesRendering(memoryLimitMB: 8192, physicalMemoryBytes: 16 * gib))
    }

    func testQueueIsOnlyQueriedWhenDrawerVisible() async throws {
        let engine = FakeEngine()
        let (store, c) = try await make(TestBooks.small, engine: engine, structure: .volumes)
        await c.enqueueBook()
        try await waitUntil("全书合成完") { (store.bookStatus?.ready ?? 0) == (store.bookStatus?.total ?? 1) }
        XCTAssertEqual(c.queueList.queryCount, 0, "抽屉没打开也在查队列")
        c.queueList.isVisible = true
        try await waitUntil("打开抽屉后读到队列") { c.queueList.doneCount > 0 }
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
        await c2.renderCurrentChapter()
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
        await c2.renderCurrentChapter()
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
        await c.renderCurrentChapter()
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
