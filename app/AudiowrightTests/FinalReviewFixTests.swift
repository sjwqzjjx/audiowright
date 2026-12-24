// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M2 终审修复：云端用不了时自动分配不能分到云端声音（I-1）、多人导入后放弃选角或引擎建不起来时
// 照常合成（I-2）、角色表旁白行改的是书的默认声音（I-3）；选角只用 OpenAI 兼容接口后，
// 接口没配好时多人导入不卡住、给提示，手动指定说话人照常可用。

import AWCore
import XCTest
@testable import Audiowright

/// 一直失败的 LLM：选角任务因此暂停。
private final class FailingLlm: LlmEngine, @unchecked Sendable {
    func completeJson(request: LlmJsonRequest) async throws -> String {
        throw LlmError.Unavailable(message: "测试：服务不可用")
    }
}

private struct NoEngine: Error {}

@MainActor
final class FinalReviewFixTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private var projects: URL { tmp.url.appendingPathComponent("projects") }

    /// 角色比本机声音多、每人台词都不少：云端可选时自动分配一定会用到云端声音。
    private static let crowd: [ScriptedCastingLlm.Role] = (0..<14).map { i in
        ScriptedCastingLlm.Role(name: "角色\(i)", gender: i.isMultiple(of: 2) ? "male" : "female",
                                age: "adult", description: "第 \(i) 个人物")
    }

    private static let crowdNovel: String = {
        var lines = ["第一章 群像", "院子里挤满了人。"]
        for round in 0..<4 {
            for r in crowd { lines.append("“这是第\(round)回了。”\(r.name)说。") }
        }
        return lines.joined(separator: "\n") + "\n"
    }()

    override func setUp() async throws {
        tmp = try TempDir("aw-final-fix")
        suiteName = "aw-final-fix-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    /// casting 为 nil 时用正式的选角引擎工厂（按设置里的 OpenAI 兼容接口造引擎）。
    private func makeModel(engine: FakeEngine = FakeEngine(delay: .milliseconds(5)),
                           casting: (@MainActor (CastingEndpoint) throws -> any LlmEngine)?)
        -> AppModel {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: MemoryCredentialStore(),
                         makeCastingEngine: casting, makeEngine: { engine })
        model = m
        return m
    }

    private func importMulti(_ m: AppModel, text: String = ImportNarrationTests.novel,
                             mode: NarrationMode = .multi) async throws {
        let store = ImportStore(projectsDirectory: projects)
        await store.open(try tmp.write(text, name: "书.txt"))
        await store.prepareNarrationChoice()
        store.chooseNarration(mode)
        let made = await store.create()
        await m.finishImport(try XCTUnwrap(made), narration: mode)
        if mode == .multi { await m.beginCasting() }
    }

    // MARK: - I-1

    func testAutoAssignNeverPicksCloudVoicesWhenCloudIsNotUsable() async throws {
        let m = makeModel { _ in ScriptedCastingLlm(roles: Self.crowd) }
        XCTAssertFalse(m.settings.localOnly, "默认没开“只用本机”")
        XCTAssertTrue(m.voicesLocalOnly, "火山没配好：声音只能用本机")
        try await importMulti(m, text: Self.crowdNovel)
        try await waitUntil("选角跑完", timeout: 20) { m.casting?.phase == .review }
        await m.applyCasting()
        let store = try XCTUnwrap(m.project)
        XCTAssertGreaterThan(store.characters.count, 12, "角色比本机声音多")
        let cloud = store.characters.compactMap(\.voiceId).filter { VoiceCatalog.option($0).isCloud }
        XCTAssertEqual(cloud, [], "云端用不了，不能分到云端声音")
        XCTAssertNil(m.renderer?.cloudBlock)
    }

    // MARK: - I-2

    /// 选角没做成：停着不合成，用户点“继续渲染”才开始。
    private func assertStaysPaused(_ m: AppModel, _ engine: FakeEngine, _ path: String) async throws {
        try await waitUntil("\(path)：不再等审核", timeout: 10) { !m.awaitingCastingApply }
        XCTAssertTrue(m.banner != nil || m.casting?.error != nil, "\(path)：要给一行提示")
        let before = engine.callCount
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, before, "\(path)：不能擅自合成")
        XCTAssertEqual(m.renderer?.state, .paused, path)
        m.renderer?.resume()
        try await waitUntil("\(path)：继续后合成", timeout: 20) { engine.callCount > before }
    }

    func testDiscardInReviewStaysPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in ScriptedCastingLlm() }
        try await importMulti(m)
        try await waitUntil("待审核", timeout: 20) { m.casting?.phase == .review }
        await m.casting?.cancel()
        try await assertStaysPaused(m, engine, "待审核时放弃")
    }

    func testDiscardWhilePausedStaysPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in FailingLlm() }
        try await importMulti(m)
        try await waitUntil("选角出错暂停", timeout: 30) {
            if case .paused = m.casting?.phase { return true }
            return false
        }
        XCTAssertTrue(m.awaitingCastingApply, "暂停时还可以续跑，先不放弃")
        await m.casting?.cancel()
        try await assertStaysPaused(m, engine, "暂停时放弃")
    }

    func testEngineThatCannotBeBuiltStaysPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in throw NoEngine() }
        try await importMulti(m)
        XCTAssertNotNil(m.casting?.error)
        try await assertStaysPaused(m, engine, "引擎建不起来")
    }

    // MARK: - OpenAI 兼容接口没配好

    func testCastingWithoutEndpointShowsHintAndStaysPaused() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine, casting: nil)
        XCTAssertFalse(m.settings.castingEndpoint.configured, "默认没配 OpenAI 兼容接口")
        try await importMulti(m)
        XCTAssertNil(m.castingConsentHost, "没有地址，不弹发送确认")
        XCTAssertEqual(m.casting?.phase, .idle, "选角没开始")
        XCTAssertEqual(m.casting?.error, AppModel.castingNeedsEndpointHint)
        try await assertStaysPaused(m, engine, "接口没配好")
    }

    func testManualSpeakerStillWorksWithoutEndpoint() async throws {
        let m = makeModel(casting: nil)
        try await importMulti(m)
        try await waitUntil("不再等选角", timeout: 10) { !m.awaitingCastingApply }
        let store = try XCTUnwrap(m.project)
        XCTAssertEqual(store.narrationMode, .multi)
        let speaker = try XCTUnwrap(store.characters.first, "书里至少有旁白这个角色")
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        await store.setSpeaker(line.id, to: speaker.id)
        XCTAssertEqual(store.segment(line.id)?.characterId, speaker.id)
        XCTAssertEqual(store.segment(line.id)?.speakerLocked, true)
        let other = try XCTUnwrap(VoiceCatalog.ordered(for: "zh").first { $0.id != store.voiceID }).id
        await store.setVoiceOverride(line.id, other)
        XCTAssertEqual(store.segment(line.id)?.voiceOverride, other)
    }

    func testCastingPanelStartWithoutEndpointExplains() async throws {
        let m = makeModel(casting: nil)
        try await importMulti(m, mode: .single)
        await m.beginCasting()
        XCTAssertNil(m.castingConsentHost)
        XCTAssertEqual(m.casting?.phase, .idle)
        XCTAssertEqual(m.casting?.error, AppModel.castingNeedsEndpointHint)
    }

    // MARK: - I-3

    func testNarratorRowChangesBookVoice() async throws {
        let m = makeModel { _ in ScriptedCastingLlm() }
        try await importMulti(m)
        try await waitUntil("待审核", timeout: 20) { m.casting?.phase == .review }
        await m.applyCasting()
        let store = try XCTUnwrap(m.project)
        let narrator = try XCTUnwrap(store.characters.first(where: \.isNarrator))
        let other = try XCTUnwrap(VoiceCatalog.ordered(for: "zh").first { $0.id != store.voiceID }).id
        await m.setCharacterVoice(narrator, to: other)
        XCTAssertEqual(store.voiceID, other, "旁白行改的是书的默认声音")
        let fresh = try XCTUnwrap(store.characters.first(where: \.isNarrator))
        XCTAssertEqual(fresh.shownVoiceID(book: store.voiceID), other, "角色表显示的就是旁白句实际用的书的声音")
    }
}
