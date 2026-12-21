// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M2 终审修复：云端用不了时自动分配不能分到云端声音（I-1）、多人导入后放弃选角或引擎建不起来时
// 照常合成（I-2）、角色表旁白行改的是书的默认声音（I-3）。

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

    private func makeModel(engine: FakeEngine = FakeEngine(delay: .milliseconds(5)),
                           casting: @escaping @MainActor (CastingEngineResolution) throws -> any LlmEngine)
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

    private func importMulti(_ m: AppModel, text: String = ImportNarrationTests.novel) async throws {
        let store = ImportStore(projectsDirectory: projects)
        await store.open(try tmp.write(text, name: "书.txt"))
        await store.prepareNarrationChoice()
        store.chooseNarration(.multi)
        let made = await store.create()
        await m.finishImport(try XCTUnwrap(made), narration: .multi)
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

    private func assertRenderingContinues(_ m: AppModel, _ engine: FakeEngine, _ path: String) async throws {
        try await waitUntil("\(path)：不再等审核", timeout: 10) { !m.awaitingCastingApply }
        XCTAssertNotNil(m.banner, "\(path)：要给一行提示")
        try await waitUntil("\(path)：照常合成", timeout: 20) { engine.callCount > 0 }
        XCTAssertNotEqual(m.renderer?.state, .paused, path)
    }

    func testDiscardInReviewContinuesRendering() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in ScriptedCastingLlm() }
        try await importMulti(m)
        try await waitUntil("待审核", timeout: 20) { m.casting?.phase == .review }
        await m.casting?.cancel()
        try await assertRenderingContinues(m, engine, "待审核时放弃")
    }

    func testDiscardWhilePausedContinuesRendering() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in FailingLlm() }
        try await importMulti(m)
        try await waitUntil("选角出错暂停", timeout: 30) {
            if case .paused = m.casting?.phase { return true }
            return false
        }
        XCTAssertTrue(m.awaitingCastingApply, "暂停时还可以续跑，先不放弃")
        await m.casting?.cancel()
        try await assertRenderingContinues(m, engine, "暂停时放弃")
    }

    func testEngineThatCannotBeBuiltContinuesRendering() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine) { _ in throw NoEngine() }
        try await importMulti(m)
        XCTAssertNotNil(m.casting?.error)
        try await assertRenderingContinues(m, engine, "引擎建不起来")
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
