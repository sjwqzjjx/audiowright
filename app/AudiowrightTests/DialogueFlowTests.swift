// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 对白“重新合成”、去标记和单句改说话人（真 Rust 核心 + 临时项目 + 假 TTS + 假 LLM）。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class DialogueFlowTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private let engine = FakeEngine(delay: .milliseconds(5))

    override func setUp() async throws {
        tmp = try TempDir("aw-dialogue-flow")
        suiteName = "aw-dialogue-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    private func open(_ text: String = CastingFlowTests.book) async throws -> (AppModel, ProjectStore) {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        let engine = engine
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: MemoryCredentialStore(),
                         makeCastingEngine: { _ in ScriptedCastingLlm() }, makeEngine: { engine })
        model = m
        await m.open(url: try await tmp.createProject(text))
        await m.renderer?.renderCurrentChapter()
        return (m, try XCTUnwrap(m.project, m.banner ?? "项目没有打开"))
    }

    private func context(_ store: ProjectStore) throws -> DialogueProject {
        DialogueProject(project: store.project, url: store.url, chapter: try XCTUnwrap(store.selectedChapterID),
                        fallback: store.voiceID)
    }

    // MARK: - 费用

    /// 费用提示和渲染器必须用同一个声音：单人朗读不看角色，旁白用书的声音。
    func testChargeUsesTheVoiceTheRendererWillUse() async throws {
        let url = try await tmp.createProject("第一章 茶馆\n风停了。\n“等了很久？”\n“刚刚到。”\n")
        let project = try Project.open(path: url.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let rows = try project.segments(chapterId: chapter.id, offset: 0, limit: 20)
        let narration = try XCTUnwrap(rows.first { $0.kind == .narration }).id
        let lines = rows.filter { $0.kind == .dialogue }.map(\.id)
        let cloud = "volc:BV001_streaming", local = "qwen3:Ryan"
        let role = try project.addCharacter(name: "甲", gender: .unknown, age: .unknown)
        let bare = try project.addCharacter(name: "乙", gender: .unknown, age: .unknown)
        _ = try project.setSegmentSpeaker(segmentId: lines[0], characterId: role)
        _ = try project.setSegmentSpeaker(segmentId: lines[1], characterId: bare)
        let context = DialogueProject(project: project, url: url, chapter: chapter.id, fallback: "qwen3:Vivian")

        func check(_ id: Int64, paid: Bool, _ note: String) throws {
            XCTAssertEqual(try context.charge(for: id, price: 50_000) != nil, paid, note)
        }
        for (book, voice) in [(cloud, local), (local, cloud)] {
            _ = try project.setDefaultVoiceId(voiceId: book)
            _ = try project.setCharacterVoice(characterId: role, voiceId: voice)
            _ = try project.setNarrationMode(mode: .single)
            try check(lines[0], paid: book == cloud, "单人：不看角色声音，书是 \(book)")
            try check(lines[1], paid: book == cloud, "单人：角色没有声音，书是 \(book)")
            try check(narration, paid: book == cloud, "单人：旁白，书是 \(book)")
            _ = try project.setNarrationMode(mode: .multi)
            try check(lines[0], paid: voice == cloud, "多人：用角色声音 \(voice)")
            try check(lines[1], paid: book == cloud, "多人：角色没有声音，用书的 \(book)")
            try check(narration, paid: book == cloud, "多人：旁白用书的 \(book)")
            for mode in [NarrationMode.single, .multi] {
                _ = try project.setNarrationMode(mode: mode)
                for id in [lines[0], narration] {
                    _ = try project.setSegmentVoiceOverride(segmentId: id, voiceId: cloud)
                    try check(id, paid: true, "单句换成云端声音")
                    _ = try project.setSegmentVoiceOverride(segmentId: id, voiceId: local)
                    try check(id, paid: false, "单句换成本机声音")
                    _ = try project.setSegmentVoiceOverride(segmentId: id, voiceId: nil)
                }
            }
        }
    }

    // MARK: - 重新合成

    func testResynthesisCompletesAndReportsCastingReviewAtOnce() async throws {
        let (m, store) = try await open()
        try await waitUntil("全部就绪") { store.segments.filter { $0.kind != .pause }.allSatisfy { $0.status == .ready } }
        let context = try context(store)
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue }).id
        let renderer = try XCTUnwrap(m.renderer)
        func key() throws -> String {
            URL(fileURLWithPath: try XCTUnwrap(store.project.segmentAudioPath(segmentId: line)))
                .deletingPathExtension().lastPathComponent
        }
        let old = try key()
        try await context.resynthesize(line, replacing: old, renderer: renderer, timeout: .seconds(10))
        XCTAssertNotEqual(try key(), old)

        // 就绪但还是旧成品时不能算完成
        do {
            try await context.resynthesize(line, replacing: "cache/audio", renderer: renderer, timeout: .seconds(2))
            XCTFail("还是旧成品，不能算完成")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("仍在排队"), error.localizedDescription)
        }

        // 远程选角开始后到审核完成，没定下说话人的台词都不受理。
        renderer.beginRemoteCasting()
        let begin = ContinuousClock.now
        do {
            try await context.resynthesize(line, replacing: try key(), renderer: renderer, timeout: .seconds(3))
            XCTFail("审核期间不受理，应当报错")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("审核"), error.localizedDescription)
            XCTAssertLessThan(ContinuousClock.now - begin, .seconds(2), "应当立即说明原因")
        }
    }

    // MARK: - 去掉标记

    func testMarkersLeaveTheSpokenTextInOneUndoableStep() async throws {
        let url = try await tmp.createProject("第一章 茶馆\n[对话]\n“等了很久？”\n“刚刚到。”[/对话]\n他说的[对话框]坏了。\n")
        let project = try Project.open(path: url.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let context = DialogueProject(project: project, url: url, chapter: chapter.id, fallback: "qwen3:Ryan")
        let before = try project.segments(chapterId: chapter.id, offset: 0, limit: 50)
        XCTAssertTrue(DialogueProject.hasMarkers(before))
        let edits = DialogueProject.markerEdits(before)
        XCTAssertFalse(edits.isEmpty)
        XCTAssertFalse(try context.markerSummary(price: 1_000_000).contains("重新合成"), "单独成句的标记去掉后没有声音")
        let inline = try XCTUnwrap(before.first { $0.textSpoken.contains("等了很久") })
        _ = try project.setSpokenTexts(revision: project.editStatus().revision,
                                       edits: [SpokenEdit(id: inline.id, text: "[对话]等了很久？")])
        let local = try context.markerSummary(price: 1_000_000)
        XCTAssertTrue(local.contains("1 句需要重新合成") && !local.contains("计费"), local)
        _ = try project.setDefaultVoiceId(voiceId: "volc:BV001_streaming")
        let summary = try context.markerSummary(price: 1_000_000)
        XCTAssertTrue(summary.contains("会再次计费"), summary)
        let marked = try project.segments(chapterId: chapter.id, offset: 0, limit: 50)
        // 看过说明之后换了声音或单价：不改，返回新的说明再确认
        XCTAssertEqual(try context.removeMarkers(confirmed: local, price: 1_000_000), summary)
        XCTAssertNotNil(try context.removeMarkers(confirmed: summary, price: 2_000_000))
        XCTAssertTrue(DialogueProject.hasMarkers(try project.segments(chapterId: chapter.id, offset: 0, limit: 50)))
        XCTAssertNil(try context.removeMarkers(confirmed: summary, price: 1_000_000))
        let after = try project.segments(chapterId: chapter.id, offset: 0, limit: 50)
        XCTAssertFalse(DialogueProject.hasMarkers(after), "\(after.map(\.textSpoken))")
        XCTAssertEqual(after.map(\.textRaw), before.map(\.textRaw), "原文不动")
        XCTAssertTrue(after.contains { $0.textSpoken.contains("对话框") }, "只去掉完整的标记")
        XCTAssertEqual(after.filter { $0.textSpoken.contains("刚刚到") }.count, 1)
        try project.replayEdit(revision: project.editStatus().revision, redo: false)
        XCTAssertEqual(try project.segments(chapterId: chapter.id, offset: 0, limit: 50).map(\.textSpoken),
                       marked.map(\.textSpoken), "一步撤销")
    }

    // MARK: - 单句改说话人

    func testLocalSpeakerChangeAppliesDirectlyAndCloudAsksFirst() async throws {
        let (m, store) = try await open()
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        let local = try store.project.addCharacter(name: "甲", gender: .unknown, age: .unknown)
        let cloud = try store.project.addCharacter(name: "乙", gender: .unknown, age: .unknown)
        _ = try store.project.setCharacterVoice(characterId: local, voiceId: "qwen3:Ryan")
        _ = try store.project.setCharacterVoice(characterId: cloud, voiceId: "volc:BV001_streaming")
        _ = try store.project.setNarrationMode(mode: .multi)
        await store.reloadVoiceAndCharacters()

        await m.changeSpeaker(of: line.id, to: local)
        XCTAssertNil(m.pendingVoiceSwitch, "没有费用时不弹窗")
        let changed = try store.project.segment(id: line.id)
        XCTAssertEqual(changed.characterId, local)
        XCTAssertTrue(changed.speakerLocked)

        await m.changeSpeaker(of: line.id, to: cloud)
        XCTAssertEqual(m.pendingVoiceSwitch?.plan.cloud.segments, 1, "云端先确认费用")
        XCTAssertEqual(try store.project.segment(id: line.id).characterId, local)
        m.pendingVoiceSwitch = nil

        try store.project.replayEdit(revision: store.project.editStatus().revision, redo: false)
        XCTAssertEqual(try store.project.segment(id: line.id).characterId, line.characterId, "可以撤销")
    }
}
