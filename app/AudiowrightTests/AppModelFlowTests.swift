// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// AppModel 级流程：打开项目、换声音、改设置、切章、关闭（真 Rust 核心 + 临时项目 + 假引擎）。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class AppModelFlowTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?

    override func setUp() async throws {
        tmp = try TempDir("aw-app-flow")
        suiteName = "aw-flow-\(UUID().uuidString)"
        // 不依赖本机装了哪些模型：目录里没有目标模型时不会作废成品
        ModelSnapshots.shared.read = { _ in Dictionary(uniqueKeysWithValues: ModelID.allCases.map { ($0, "test") }) }
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        ModelSnapshots.shared.read = ModelSnapshots.scan
        tmp = nil
    }

    /// 不连推理服务、不写用户偏好；所有渲染器共用同一个假引擎，便于数请求。
    private func makeModel(_ engine: FakeEngine, memoryLimitMB: Int = 4_000) -> AppModel {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = memoryLimitMB
        settings.maxLanes = 2
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        let m = AppModel(settings: settings, recents: recents, client: nil,
                         configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        model = m
        return m
    }

    private func openBook(_ text: String, engine: FakeEngine, memoryLimitMB: Int = 4_000) async throws
        -> (AppModel, ProjectStore) {
        let m = makeModel(engine, memoryLimitMB: memoryLimitMB)
        await m.open(url: try await tmp.createProject(text))
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "项目没有打开")
        return (m, store)
    }

    /// 有正文的句子（停顿、空白句不调引擎）。
    private func spokenTexts(_ store: ProjectStore) -> [String] {
        store.segments.map(\.textSpoken).filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    // MARK: - C1 换声音

    func testChangeVoiceMidChapterRerendersEverySentenceWithNewVoice() async throws {
        let engine = FakeEngine(delay: .milliseconds(40))
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("先合成几句") { store.segments.filter { $0.status == .ready }.count >= 4 }
        await m.setVoice("qwen3:ryan")
        XCTAssertEqual(store.voiceID, "qwen3:ryan")
        try await waitUntil("换声音后全部就绪", timeout: 40) {
            !store.segments.isEmpty && store.segments.allSatisfy { $0.status == .ready }
        }
        let ryan = Set(engine.requests.filter { $0.voiceId == "qwen3:ryan" }.map(\.text))
        let missing = spokenTexts(store).filter { !ryan.contains($0) }
        XCTAssertEqual(missing, [], "这些句子没有按新声音重新合成")
    }

    // MARK: - I1 重启串行化

    func testRapidSettingsChangesEndOnLatestProfileWithoutBusy() async throws {
        let engine = FakeEngine(delay: .milliseconds(30))
        let (m, _) = try await openBook(TestBooks.big(chapters: 1, sentences: 30), engine: engine)
        var tasks: [Task<Void, Never>] = []
        for lanes in [1, 3, 2, 4, 1, 3] {
            m.settings.maxLanes = lanes
            tasks.append(Task { await m.applyRenderSettings() })
        }
        m.settings.memoryLimitMB = 10_000
        tasks.append(Task { await m.applyRenderSettings() })
        for t in tasks { await t.value }
        XCTAssertNil(m.banner)
        XCTAssertNil(m.renderer?.lastError)
        XCTAssertEqual(m.renderer?.profile, m.settings.renderProfile, "渲染器档位与设置不一致")
        XCTAssertEqual(m.renderer?.isRunning, true)
    }

    func testCloseDuringRestartThenReopenIsNotBusy() async throws {
        let engine = FakeEngine(delay: .milliseconds(30))
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 30), engine: engine)
        let url = store.url
        let old = try XCTUnwrap(m.renderer)
        m.settings.maxLanes = 3
        let restart = Task { await m.applyRenderSettings() }
        await Task.yield()
        await m.closeProject()
        await restart.value
        XCTAssertFalse(old.isRunning, "关闭项目后旧渲染器还挂着")
        await m.open(url: url)
        await m.renderer?.renderCurrentChapter()
        XCTAssertNil(m.banner, "重新打开同一本书报错")
        XCTAssertEqual(m.renderer?.isRunning, true)
    }

    // MARK: - I2 换模型档位

    func testModelProfileChangeRerendersReadySentences() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 8), engine: engine)
        XCTAssertEqual(m.renderer?.profile.modelID, .qwen3CustomVoice0_6B)
        try await waitUntil("旧档位全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let before = engine.callCount
        m.settings.memoryLimitMB = 10_000
        await m.applyRenderSettings()
        XCTAssertEqual(m.renderer?.profile.modelID, .qwen3CustomVoice1_7B)
        try await waitUntil("新档位重新合成", timeout: 30) {
            let fresh = Set(engine.requests.dropFirst(before).map(\.text))
            return self.spokenTexts(store).allSatisfy { fresh.contains($0) }
        }
        try await waitUntil("新档位全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
    }

    func testLaneOnlyChangeKeepsReadySentences() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 8), engine: engine, memoryLimitMB: 12_000)
        try await waitUntil("全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let before = engine.callCount
        m.settings.maxLanes = 1
        await m.applyRenderSettings()
        XCTAssertEqual(m.renderer?.profile.lanes, 1)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, before, "只改通道数不该重做已就绪的句子")
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready })
    }

    // MARK: - I3 引擎不可用后恢复

    func testSettingsChangeResumesUnavailableEngine() async throws {
        let engine = FakeEngine()
        engine.setUnavailable(true)
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        let r = try XCTUnwrap(m.renderer)
        try await waitUntil("进入引擎不可用") { if case .engineUnavailable = r.state { true } else { false } }
        engine.setUnavailable(false)
        let folder = tmp.url.path
        await m.previewSettings { $0.modelsDirectory = folder }
        XCTAssertEqual(m.settings.modelsDirectory, folder)
        try await waitUntil("改模型目录后自动恢复") { store.segments.allSatisfy { $0.status == .ready } }
    }

    // MARK: - I4 切章只切换，不合成

    /// 打开书、点目录里的章节都不合成；明确要求后才开始。
    func testBrowsingChaptersNeverStartsRendering() async throws {
        let engine = FakeEngine()
        let m = makeModel(engine)
        await m.open(url: try await tmp.createProject(TestBooks.big(chapters: 4, sentences: 3)))
        let store = try XCTUnwrap(m.project)
        for chapter in store.chapters { await m.selectChapter(chapter.id) }
        // 没合成过的章改字也不会因此开始
        let edited = await store.updateText(store.segments[1].id, "改过的一句话。")
        XCTAssertTrue(edited)
        m.afterEdit()
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertEqual(engine.callCount, 0, "点章节就开始合成了")
        XCTAssertTrue(try store.project.queue().isEmpty)
        let current = try XCTUnwrap(store.selectedChapterID)
        await m.renderer?.enqueueChapter(current)
        try await waitUntil("要求后才合成") { store.segments.allSatisfy { $0.status == .ready } }
        let calls = engine.callCount
        await m.selectChapter(store.chapters[0].id)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, calls, "合成完一章后切到别的章也不合成")
    }

    func testSwitchingChaptersDoesNotRetryFailedSentences() async throws {
        let marker = "这一句会失败"
        let engine = FakeEngine(failMarker: marker)
        let (m, store) = try await openBook(TestBooks.big(chapters: 2, sentences: 4, failMarker: marker), engine: engine)
        let first = try XCTUnwrap(store.selectedChapterID)
        let bad = try XCTUnwrap(store.segments.first { $0.textRaw.contains(marker) })
        try await waitUntil("先失败", timeout: 30) { store.segment(bad.id)?.status == .failed }
        let attempts = engine.requests.filter { $0.text.contains(marker) }.count
        await m.selectChapter(store.chapters[1].id)
        await m.selectChapter(first)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(engine.requests.filter { $0.text.contains(marker) }.count, attempts, "切章自动重试了失败句")
        XCTAssertEqual(store.segment(bad.id)?.status, .failed)
    }

    func testExplicitRenderChapterQueuesIt() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 3, sentences: 3), engine: engine)
        let last = try XCTUnwrap(store.chapters.last)
        await m.renderer?.enqueueChapter(last.id)
        try await waitUntil("明确要求的章合成完") { store.chapterStatus[last.id]?.ready == store.chapterStatus[last.id]?.total }
        let project = store.project
        let queue = try await Task.detached { try project.queue() }.value
        XCTAssertTrue(queue.contains { $0.chapterId == last.id })
    }

    func testEditedSentenceIsRerenderedAfterIdle() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 3), engine: engine)
        try await waitUntil("全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let target = store.segments[1]
        let ok = await store.updateText(target.id, "改过的一句话。")
        XCTAssertTrue(ok)
        m.afterEdit()
        try await waitUntil("改过的句子重新合成") { engine.requests.contains { $0.text == "改过的一句话。" } }
    }

    // MARK: - I5 错误在制作页显示

    func testProjectErrorShowsInStudioBannerAndCanBeDismissed() async throws {
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 3), engine: FakeEngine())
        let ok = await store.updateText(store.segments[1].id, "   ")
        XCTAssertFalse(ok)
        let message = try XCTUnwrap(m.studioMessage, "改字失败没有提示")
        XCTAssertFalse(message.isEmpty)
        m.dismissStudioMessage()
        XCTAssertNil(m.studioMessage)
    }

    func testEnqueueAfterRendererStoppedShowsMessage() async throws {
        let (m, _) = try await openBook(TestBooks.big(chapters: 1, sentences: 3), engine: FakeEngine())
        let r = try XCTUnwrap(m.renderer)
        await r.shutdown()
        await r.enqueueBook()
        XCTAssertNotNil(r.lastError, "渲染器停了之后入队没有任何提示")
        XCTAssertEqual(m.studioMessage, r.lastError)
    }
}

extension AppModelFlowTests {
    func testM4ChangeRequiresFreshPreviewAndRestoresOriginalVoice() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 4), engine: engine)
        try await waitUntil("全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let original = store.voiceID
        let proposed = VoiceSwitch.narrator(voiceId: "qwen3:eric")
        await m.previewSwitch(proposed)
        let plan = try XCTUnwrap(m.pendingVoiceSwitch)
        XCTAssertEqual(plan.plan.cloud.segments, 0)
        XCTAssertFalse(plan.plan.segmentIds.isEmpty)
        XCTAssertEqual(store.voiceID, original)
        m.pendingVoiceSwitch = nil
        XCTAssertEqual(store.voiceID, original)
        await m.previewSwitch(proposed)
        try await m.commitSwitch(XCTUnwrap(m.pendingVoiceSwitch))
        XCTAssertEqual(store.voiceID, "qwen3:eric")
        await m.undoVoiceSwitch()
        XCTAssertEqual(store.voiceID, original)
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready })
    }

    func testM4ModelSwitchCanKeepAudioAndUndoSettings() async throws {
        let engine = FakeEngine()
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 4), engine: engine, memoryLimitMB: 12_000)
        try await waitUntil("全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        let calls = engine.callCount
        await m.previewSettings { $0.preferSmall = true }
        XCTAssertFalse(m.settings.preferSmall)
        try await m.commitSwitch(XCTUnwrap(m.pendingVoiceSwitch), keep: true)
        XCTAssertTrue(m.settings.preferSmall)
        XCTAssertEqual(m.renderer?.profile.modelID, .qwen3CustomVoice0_6B)
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready })
        XCTAssertEqual(engine.callCount, calls)
        await m.undoVoiceSwitch()
        XCTAssertFalse(m.settings.preferSmall)
        XCTAssertEqual(m.renderer?.profile.modelID, .qwen3CustomVoice1_7B)
    }
}
