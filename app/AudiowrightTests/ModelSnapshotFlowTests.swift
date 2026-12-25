// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 模型快照与成品：旧工程打开后零重算、模型目录卡住时有状态、版本更新由用户决定、撤销档位连设置一起还原。

import AWCore
import AWInferenceProtocol
import SQLite3
import XCTest
@testable import Audiowright

@MainActor
final class ModelSnapshotFlowTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private var modelsVariable: String?

    override func setUp() async throws {
        // 真模型测试会设 AW_MODELS_DIR，它盖过设置里的目录；这里要靠换目录测试，先拿掉，结束时还原。
        let key = InferenceSettings.modelsDirectoryEnvironmentKey
        modelsVariable = ProcessInfo.processInfo.environment[key]
        unsetenv(key)
        tmp = try TempDir("aw-snapshots")
        suiteName = "aw-snapshots-\(UUID().uuidString)"
        install("aaa")
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        ModelSnapshots.shared.read = ModelSnapshots.scan
        ModelSnapshots.shared.timeout = .seconds(3)
        if let modelsVariable { setenv(InferenceSettings.modelsDirectoryEnvironmentKey, modelsVariable, 1) }
        tmp = nil
    }

    /// 模型目录里所有模型都装着同一个快照。
    private func install(_ version: String) {
        ModelSnapshots.shared.read = { _ in Dictionary(uniqueKeysWithValues: ModelID.allCases.map { ($0, version) }) }
    }

    private func makeModel(_ engine: FakeEngine) -> AppModel {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 12_000
        settings.modelsDirectory = tmp.url.path
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        let m = AppModel(settings: settings, recents: recents, client: nil,
                         configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        model = m
        return m
    }

    private func renderedBook(_ engine: FakeEngine, sentences: Int = 5) async throws -> (AppModel, ProjectStore) {
        let m = makeModel(engine)
        await m.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: sentences)))
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        try await waitUntil("全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        return (m, store)
    }

    private func execute(_ url: URL, _ sql: String) throws {
        var db: OpaquePointer?
        guard sqlite3_open(url.appendingPathComponent("project.sqlite").path, &db) == SQLITE_OK else {
            throw StudioFailure("数据库打不开")
        }
        defer { sqlite3_close(db) }
        var message: UnsafeMutablePointer<CChar>?
        guard sqlite3_exec(db, sql, nil, nil, &message) == SQLITE_OK else {
            throw StudioFailure(message.map { String(cString: $0) } ?? "执行失败")
        }
    }

    /// 合成好一本书，再把数据库改回 v13：裸模型名、没有清单和后来加的表、列。
    private func v13Book(_ engine: FakeEngine) async throws -> URL {
        let (m, store) = try await renderedBook(engine)
        let url = store.url
        await m.closeProject()
        try execute(url, """
        UPDATE segment SET model_profile='qwen3-tts-1.7b-customvoice-8bit', model_id='qwen3-tts-1.7b-customvoice-8bit'
            WHERE render_key IS NOT NULL;
        DROP TABLE render_manifest; DROP TABLE mix_event;
        ALTER TABLE edit_log DROP COLUMN settings_before; ALTER TABLE edit_log DROP COLUMN settings_after;
        UPDATE schema_version SET version=13;
        """)
        return url
    }

    private func assertPlayable(_ store: ProjectStore, line: UInt = #line) throws {
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready }, "有句子变成待重算", line: line)
        for segment in store.segments where segment.kind != .pause {
            XCTAssertNotNil(try store.project.segmentAudioPath(segmentId: segment.id), segment.textRaw, line: line)
        }
    }

    // MARK: - 旧工程

    func testV13BookOpensWithoutRerenderingAndStillExports() async throws {
        let engine = FakeEngine()
        let url = try await v13Book(engine)
        let calls = engine.callCount
        let m = try XCTUnwrap(model)
        await m.open(url: url)
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        XCTAssertEqual(m.renderer?.profile.presetKey, "qwen3-tts-1.7b-customvoice-8bit@aaa")
        await m.renderer?.enqueueBook()
        try await Task.sleep(for: .milliseconds(500))
        await store.refreshAfterStaleChange()
        try assertPlayable(store)
        XCTAssertEqual(engine.callCount, calls, "打开旧书触发了重算")
        XCTAssertFalse(m.showsModelUpdate, "旧书没有版本信息，不能说它是旧版本")

        let export = ExportController(store: store, directory: tmp.url.appendingPathComponent("out", isDirectory: true))
        export.start()
        try await waitUntil("导出结束", timeout: 60) { if case .running = export.phase { false } else { true } }
        guard case .finished = export.phase else { return XCTFail("导出没有成功：\(export.phase)") }
    }

    /// 目录读不到（外置盘没挂）时，连“模型不同”也无从判断，成品一律保留。
    func testUnreadableModelDirectoryKeepsAudio() async throws {
        let engine = FakeEngine()
        let url = try await v13Book(engine)
        ModelSnapshots.shared.read = { _ in [:] }
        let calls = engine.callCount
        let m = try XCTUnwrap(model)
        m.settings.preferSmall = true
        await m.open(url: url)
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        try await Task.sleep(for: .milliseconds(400))
        await store.refreshAfterStaleChange()
        try assertPlayable(store)
        XCTAssertEqual(engine.callCount, calls)
    }

    func testStuckModelDirectoryHasClearStateAndRecovers() async throws {
        let engine = FakeEngine()
        let url = try await v13Book(engine)
        let gate = DispatchSemaphore(value: 0)
        ModelSnapshots.shared.timeout = .milliseconds(200)
        ModelSnapshots.shared.read = { _ in
            gate.wait()
            gate.signal()
            return Dictionary(uniqueKeysWithValues: ModelID.allCases.map { ($0, "bbb") })
        }
        let m = try XCTUnwrap(model)
        m.settings.modelsDirectory = tmp.url.appendingPathComponent("外置盘").path
        let began = ContinuousClock.now
        XCTAssertEqual(m.settings.renderProfile.presetKey, "qwen3-tts-1.7b-customvoice-8bit")
        XCTAssertLessThan(ContinuousClock.now - began, .milliseconds(100), "主线程读了模型目录")
        await m.open(url: url)
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        let r = try XCTUnwrap(m.renderer)
        XCTAssertTrue(r.isRunning)
        XCTAssertNotNil(r.modelNotice)
        try assertPlayable(store)
        gate.signal()
        try await waitUntil("读到后自动换上快照") { r.modelNotice == nil && r.profile.presetKey.hasSuffix("@bbb") }
        try await waitUntil("重新启动") { r.isRunning }
        try assertPlayable(store)
    }

    // MARK: - 版本更新

    func testUpdatedSnapshotAsksInsteadOfDiscarding() async throws {
        let engine = FakeEngine()
        let (m, first) = try await renderedBook(engine)
        let url = first.url
        await m.closeProject()
        install("bbb")
        let calls = engine.callCount
        await m.open(url: url)
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project)
        try assertPlayable(store)
        XCTAssertTrue(m.showsModelUpdate)
        XCTAssertEqual(m.renderer?.outdatedLines, UInt32(store.segments.count))
        m.keepModelUpdate()
        XCTAssertFalse(m.showsModelUpdate)
        await m.renderer?.restart()
        XCTAssertFalse(m.showsModelUpdate, "选过保留后又提示")
        XCTAssertEqual(engine.callCount, calls)

        await m.previewOutdatedRedo()
        let pending = try XCTUnwrap(m.pendingVoiceSwitch)
        XCTAssertEqual(pending.plan.segmentIds.count, store.segments.count)
        try await m.commitSwitch(pending)
        try await waitUntil("按新版本重做") { engine.callCount >= calls + store.segments.count }
        try await waitUntil("再次就绪") { store.segments.allSatisfy { $0.status == .ready } }
        XCTAssertEqual(m.renderer?.outdatedLines, 0)
    }

    // MARK: - 切换与撤销

    func testHistoryUndoRestoresProfileSettingsAndAudio() async throws {
        let engine = FakeEngine()
        let (m, store) = try await renderedBook(engine)
        await m.previewSettings { $0.preferSmall = true }
        try await m.commitSwitch(XCTUnwrap(m.pendingVoiceSwitch))
        XCTAssertTrue(m.settings.preferSmall)
        try await waitUntil("换小模型后就绪", timeout: 40) { store.segments.allSatisfy { $0.status == .ready } }
        let calls = engine.callCount
        let r = try XCTUnwrap(m.renderer)
        let undone = await r.replayEdit(revision: try store.project.editStatus().revision, redo: false)
        XCTAssertTrue(undone, store.banner ?? "")
        XCTAssertFalse(m.settings.preferSmall, "撤销没有还原档位设置")
        XCTAssertEqual(r.profile.modelID, .qwen3CustomVoice1_7B)
        try await Task.sleep(for: .milliseconds(400))
        await store.refreshAfterStaleChange()
        try assertPlayable(store)
        XCTAssertEqual(engine.callCount, calls, "撤销后又重算")
        let redone = await r.replayEdit(revision: try store.project.editStatus().revision, redo: true)
        XCTAssertTrue(redone, store.banner ?? "")
        XCTAssertTrue(m.settings.preferSmall)
        XCTAssertEqual(r.profile.modelID, .qwen3CustomVoice0_6B)
    }

    /// 预览确认框打开期间渲染照常完成句子，接受不能因此被拒；接受后不再按旧声音取新句。
    func testSwitchIsAcceptedWhileRendering() async throws {
        let engine = FakeEngine(delay: .milliseconds(40))
        let m = makeModel(engine)
        await m.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 40)))
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        try await waitUntil("开始合成") { engine.callCount > 2 }
        await m.previewSwitch(.narrator(voiceId: "qwen3:ryan"))
        let pending = try XCTUnwrap(m.pendingVoiceSwitch)
        let before = engine.callCount
        try await waitUntil("预览期间又合成了几句") { engine.callCount > before + 4 }
        try await m.commitSwitch(pending)
        XCTAssertEqual(store.voiceID, "qwen3:ryan")
        let switched = engine.requests.firstIndex { $0.voiceId == "qwen3:ryan" } ?? engine.callCount
        try await waitUntil("新声音全部就绪", timeout: 40) { store.segments.allSatisfy { $0.status == .ready } }
        XCTAssertTrue(engine.requests.dropFirst(switched).allSatisfy { $0.voiceId == "qwen3:ryan" })
        XCTAssertNotEqual(m.renderer?.state, .paused, "接受后没有继续合成")
    }

    /// 影响 0 句时没有可确认的，直接应用。
    func testSwitchWithoutAffectedLinesSkipsConfirmation() async throws {
        let engine = FakeEngine()
        let (m, store) = try await renderedBook(engine)
        let calls = engine.callCount
        await m.previewSettings { $0.memoryLimitMB = 14_000 }
        XCTAssertNil(m.pendingVoiceSwitch, "影响 0 句也弹确认")
        XCTAssertNil(m.voiceFailure)
        XCTAssertEqual(m.settings.memoryLimitMB, 14_000)
        XCTAssertEqual(m.configBox.value.memoryLimitMB, m.settings.serviceConfig.memoryLimitMB)
        try assertPlayable(store)
        XCTAssertEqual(engine.callCount, calls)
    }

    /// 只有暂不朗读的章会受影响：成品同样会作废，必须先确认。
    func testLosingAudioInUnnarratedChaptersNeedsConfirmation() async throws {
        let engine = FakeEngine()
        let (m, store) = try await renderedBook(engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try store.project.setChapterNarrate(chapterId: chapter, narrate: false)
        await m.previewSwitch(.narrator(voiceId: "qwen3:ryan"))
        let pending = try XCTUnwrap(m.pendingVoiceSwitch, "没确认就让成品作废了")
        XCTAssertTrue(pending.plan.segmentIds.isEmpty)
        XCTAssertGreaterThan(pending.plan.mutedReady, 0)
        XCTAssertTrue(pending.summary.contains("暂不朗读"), pending.summary)
        XCTAssertTrue(try store.project.segments(chapterId: chapter, offset: 0, limit: 100).allSatisfy { $0.status == .ready })
        try await m.commitSwitch(pending)
        XCTAssertEqual(store.voiceID, "qwen3:ryan")
    }

    /// 确认框打开期间不再合成受影响的云端句，本机句照常；取消后恢复原状。
    /// 没配置云端时，核心一取到云端句就会报“被拦下”，用它判断有没有取。
    func testOpenConfirmationHoldsAffectedCloudLines() async throws {
        let engine = FakeEngine()
        let m = makeModel(engine)
        await m.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 6)))
        await m.renderer?.renderCurrentChapter()
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        let r = try XCTUnwrap(m.renderer)
        try await waitUntil("先全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        r.pause()
        let cloud = store.segments[2].id, local = store.segments[4].id
        _ = try store.project.setSegmentVoiceOverride(segmentId: cloud, voiceId: "volc:BV700_streaming")
        // 回听占用时重新合成只排队、不解除暂停，留一句本机句等继续
        await r.beginReadbackHold()
        await r.regenerate(local)
        r.endReadbackHold()
        let calls = engine.callCount
        await m.previewSwitch(.replace(from: "volc:BV700_streaming", to: "qwen3:ryan"))
        XCTAssertEqual(m.pendingVoiceSwitch?.plan.segmentIds, [cloud])
        XCTAssertEqual(r.heldCloudLines, [cloud])
        XCTAssertEqual(r.state, .paused, "打开确认框不能解除用户的暂停")
        r.resume()
        try await waitUntil("本机句照常") { engine.callCount == calls + 1 }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(r.cloudBlock, "确认框打开期间仍去取受影响的云端句")
        // 内部重启后仍然扣住
        await r.restart()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(r.cloudBlock, "重启后忘了扣住")

        r.pause()
        m.pendingVoiceSwitch = nil
        XCTAssertEqual(r.heldCloudLines, [])
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(r.state, .paused, "取消后不能恢复用户原本的暂停")
        XCTAssertNil(r.cloudBlock)
        await r.renderCurrentChapter()
        r.resume()
        try await waitUntil("放开后照常处理云端句") { r.cloudBlock != nil }
    }

    /// 点“应用”时确认框先关掉、应用随后才开始，中间不能放开；做完后全部放开。
    func testHoldLastsUntilTheSwitchIsApplied() async throws {
        let engine = FakeEngine()
        let (m, store) = try await renderedBook(engine)
        let r = try XCTUnwrap(m.renderer)
        await m.previewSwitch(.narrator(voiceId: "qwen3:ryan"))
        let pending = try XCTUnwrap(m.pendingVoiceSwitch)
        m.confirmSwitch(pending)
        m.pendingVoiceSwitch = nil
        XCTAssertEqual(r.heldCloudLines, pending.plan.segmentIds)
        try await waitUntil("已应用") { store.voiceID == "qwen3:ryan" && !m.switchingVoice }
        XCTAssertEqual(r.heldCloudLines, [])
        try await waitUntil("新声音全部就绪") { store.segments.allSatisfy { $0.status == .ready } }
        XCTAssertNil(m.voiceFailure)
    }

    func testReplayingSettingsKeepsLaterChanges() {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 12_000
        let from = VoiceSettings(settings)
        var to = from
        to.preferSmall = true
        to.memoryLimitMB = 6_000
        var now = from
        now.memoryLimitMB = 16_000
        let result = now.replaying(from: from, to: to)
        XCTAssertTrue(result.preferSmall)
        XCTAssertEqual(result.memoryLimitMB, 16_000, "之后另改的设置被撤销覆盖")
        XCTAssertEqual(from.encoded.flatMap(VoiceSettings.init(encoded:)), from)
    }
}
