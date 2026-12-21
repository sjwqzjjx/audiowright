// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// D19：导入向导里的“单人朗读 / 多人演播”：推荐规则、向导状态、写库，以及多人演播导入后的选角与渲染顺序。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class ImportNarrationTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private var projects: URL { tmp.url.appendingPathComponent("projects") }

    /// 一章小说：12 处引号对话，台词占正文的大头。
    static let novel: String = {
        var lines = ["第一章 雨夜", "雨是从傍晚开始下的。"]
        for i in 0..<12 {
            lines.append(i.isMultiple(of: 2) ? "“你来了，第\(i)次了。”林舟没有抬头。" : "“我当然会来。”苏晚把伞靠在门边。")
        }
        lines.append("他把信推到她面前。")
        return lines.joined(separator: "\n") + "\n"
    }()

    /// 两章说明文，没有引号对话。
    static let essay = "第一章 概论\n本章介绍声音合成的基本概念和常用术语。\n第二章 方法\n这里说明采样、分句与响度处理的步骤。\n"

    override func setUp() async throws {
        tmp = try TempDir("aw-import-narration")
        suiteName = "aw-import-narration-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    private func importStore(_ text: String) async throws -> ImportStore {
        let store = ImportStore(projectsDirectory: projects)
        await store.open(try tmp.write(text, name: "书.txt"))
        XCTAssertEqual(store.phase, .ready)
        return store
    }

    // MARK: - 推荐规则

    func testAdviceRecommendsMultiWhenDialogueIsCommon() {
        let advice = NarrationAdvice(DialogueStats(dialogueSegments: 40, dialogueChars: 300, totalChars: 1_000))
        XCTAssertEqual(advice.mode, .multi)
        XCTAssertTrue(advice.reason.contains("30%"), advice.reason)
    }

    func testAdviceRecommendsSingleWhenDialogueIsRare() {
        let advice = NarrationAdvice(DialogueStats(dialogueSegments: 40, dialogueChars: 100, totalChars: 1_000))
        XCTAssertEqual(advice.mode, .single)
        XCTAssertTrue(advice.reason.contains("10%"), advice.reason)
    }

    func testAdviceNeedsEnoughDialogueLines() {
        let advice = NarrationAdvice(DialogueStats(dialogueSegments: 5, dialogueChars: 60, totalChars: 100))
        XCTAssertEqual(advice.mode, .single, "对话太少，分角色没有意义")
        XCTAssertTrue(advice.reason.contains("5 处"), advice.reason)
    }

    func testAdviceOnEmptyText() {
        let advice = NarrationAdvice(DialogueStats(dialogueSegments: 0, dialogueChars: 0, totalChars: 0))
        XCTAssertEqual(advice.mode, .single)
        XCTAssertFalse(advice.reason.isEmpty)
    }

    func testAdviceThresholdBoundary() {
        XCTAssertEqual(NarrationAdvice(DialogueStats(dialogueSegments: 10, dialogueChars: 150, totalChars: 1_000)).mode, .multi)
        XCTAssertEqual(NarrationAdvice(DialogueStats(dialogueSegments: 10, dialogueChars: 149, totalChars: 1_000)).mode, .single)
        XCTAssertEqual(NarrationAdvice(DialogueStats(dialogueSegments: 9, dialogueChars: 900, totalChars: 1_000)).mode, .single)
    }

    // MARK: - 向导状态

    func testNovelDefaultsToMulti() async throws {
        let store = try await importStore(Self.novel)
        await store.prepareNarrationChoice()
        XCTAssertEqual(store.advice?.mode, .multi)
        XCTAssertEqual(store.narrationMode, .multi)
    }

    func testEssayDefaultsToSingle() async throws {
        let store = try await importStore(Self.essay)
        await store.prepareNarrationChoice()
        XCTAssertEqual(store.advice?.mode, .single)
        XCTAssertEqual(store.narrationMode, .single)
    }

    func testUserChoiceIsKeptWhenAdviceIsRecomputed() async throws {
        let store = try await importStore(Self.novel)
        await store.prepareNarrationChoice()
        store.chooseNarration(.single)
        // 回到上一步改了分章，再进最后一步：推荐重新算，但用户的选择不变
        await store.prepareNarrationChoice()
        XCTAssertEqual(store.narrationMode, .single)
        XCTAssertEqual(store.advice?.mode, .multi)
    }

    func testCreateWritesNarrationMode() async throws {
        let store = try await importStore(Self.essay)
        await store.prepareNarrationChoice()
        store.chooseNarration(.multi)
        let made = await store.create()
        let summary = try XCTUnwrap(made)
        XCTAssertEqual(try Project.open(path: summary.path).narrationMode(), .multi)
    }

    // MARK: - 建好之后

    private func makeModel(engine: FakeEngine, llm: any LlmEngine = ScriptedCastingLlm(),
                           configure: (AppSettings) -> Void = { _ in }) -> AppModel {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        configure(settings)
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: MemoryCredentialStore(),
                         makeCastingEngine: { _ in llm }, makeEngine: { engine })
        model = m
        return m
    }

    private func created(_ text: String, mode: NarrationMode) async throws -> ProjectSummary {
        let store = try await importStore(text)
        await store.prepareNarrationChoice()
        store.chooseNarration(mode)
        let made = await store.create()
        return try XCTUnwrap(made)
    }

    func testMultiImportCastsFirstAndRendersOnlyAfterApply() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine)
        let summary = try await created(Self.novel, mode: .multi)
        await m.finishImport(summary, narration: .multi)
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("自动选角跑完", timeout: 20) { casting.phase == .review }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(engine.callCount, 0, "待审核期间不合成")
        XCTAssertEqual(m.renderer?.state, .paused)
        await m.applyCasting()
        try await waitUntil("应用后开始整书合成", timeout: 20) { engine.callCount > 0 }
        try await waitUntil("整书排进了队列", timeout: 10) { (m.renderer?.queued ?? 0) > 0 }
    }

    func testMultiImportWithOpenAIAsksConsentFirst() async throws {
        let m = makeModel(engine: FakeEngine(delay: .milliseconds(5))) { s in
            s.castingEngine = CastingEngineChoice.openAI.rawValue
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        let summary = try await created(Self.novel, mode: .multi)
        await m.finishImport(summary, narration: .multi)
        XCTAssertEqual(m.castingConsentHost, "llm.example.com", "先问能不能发送")
        XCTAssertEqual(m.casting?.phase, .idle)
        await m.confirmCastingConsent()
        try await waitUntil("确认后开始选角", timeout: 20) { m.casting?.phase == .review }
    }

    func testCancellingAutoCastingResumesRendering() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine, llm: ScriptedCastingLlm(holdAfter: 0))
        let summary = try await created(Self.novel, mode: .multi)
        await m.finishImport(summary, narration: .multi)
        XCTAssertEqual(m.casting?.phase, .running)
        await m.casting?.cancel()
        try await waitUntil("放弃选角后照常合成", timeout: 20) { engine.callCount > 0 }
    }

    func testSingleImportBehavesAsBefore() async throws {
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = makeModel(engine: engine)
        let summary = try await created(Self.novel, mode: .single)
        await m.finishImport(summary, narration: .single)
        XCTAssertEqual(m.casting?.phase, .idle, "单人朗读不跑选角")
        XCTAssertEqual(m.project?.narrationMode, .single)
        try await waitUntil("当前章照常合成", timeout: 20) { engine.callCount > 0 }
    }
}
