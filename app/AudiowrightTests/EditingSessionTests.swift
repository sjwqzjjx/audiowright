// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI
import XCTest
@testable import Audiowright

@MainActor
final class EditingSessionTests: XCTestCase {
    func testSelectionAndDictionaryPreviewAreBoundToRevision() async throws {
        let tmp = try TempDir("aw-refine")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(CastingFlowTests.book)
        let store = try await ProjectStore.open(url: url)
        let session = EditingSession(store)
        let rows = store.segments.filter { $0.kind == .dialogue }
        session.first = try XCTUnwrap(rows.last).id
        session.current = try XCTUnwrap(rows.first).id
        await session.load()
        XCTAssertEqual(session.selection.first?.id, rows.first?.id)
        XCTAssertEqual(session.selection.last?.id, rows.last?.id)
        let rev = try XCTUnwrap(session.history).revision
        let action = RefineAction.reading(nil, "你", "您")
        XCTAssertEqual(try action.run(store.project, preview: true, revision: rev), 3)
        XCTAssertTrue(try store.project.readingRules().isEmpty)
        let other = try await ProjectStore.open(url: url)
        try other.project.saveScene(start: rows[0].id, place: "门厅", moment: "", people: "", locked: true)
        XCTAssertThrowsError(try action.run(store.project, preview: false, revision: rev))
        await session.load()
        XCTAssertEqual(session.scenes.first?.place, "门厅")
        let next = try XCTUnwrap(session.history).revision
        XCTAssertEqual(try action.run(store.project, preview: false, revision: next), 3)
        XCTAssertTrue(try store.project.segment(id: rows[0].id).textSpoken.contains("您"))
        try store.project.replayEdit(revision: next + 1, redo: false)
        XCTAssertEqual(try store.project.segment(id: rows[0].id).textSpoken, rows[0].textSpoken)
    }

    func testDraftSwapCanBeReversedAndAppliedAsOneEdit() async throws {
        let tmp = try TempDir("aw-review-swap")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(CastingFlowTests.book)
        let store = try await ProjectStore.open(url: url)
        let casting = CastingStore(store: store)
        await casting.start(engine: ScriptedCastingLlm(), label: "测试", secondsPerBatch: 1)
        try await waitUntil("准备审核") { casting.phase == .review }
        let version = try XCTUnwrap(casting.reviewVersion)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let drafts = try store.project.draftSpeakers(chapterId: chapter)
        let item = try XCTUnwrap(drafts.first)
        let new = try XCTUnwrap(casting.availableSpeakers.first { $0 != item.value })
        let swap = [item.key: new]
        casting.stageSwap(swap, version: version - 1)
        XCTAssertTrue(casting.corrections.isEmpty)
        casting.stageSwap(swap, version: version)
        XCTAssertEqual(casting.corrections, swap)
        casting.undoSwap()
        XCTAssertTrue(casting.corrections.isEmpty)
        casting.stageSwap(swap, version: version)
        let applied = await casting.apply()
        XCTAssertTrue(applied, casting.error ?? "")
        XCTAssertEqual(casting.previewChapter, chapter)
        let p = store.project
        XCTAssertTrue(try p.segment(id: item.key).speakerLocked)
        try p.replayEdit(revision: p.editStatus().revision, redo: false)
        XCTAssertFalse(try p.segment(id: item.key).speakerLocked)
        XCTAssertFalse(try p.characters().contains { $0.name == new })
        let reopened = try await ProjectStore.open(url: url)
        try reopened.project.replayEdit(revision: reopened.project.editStatus().revision, redo: true)
        XCTAssertTrue(try reopened.project.segment(id: item.key).speakerLocked)
        XCTAssertTrue(try reopened.project.characters().contains { $0.name == new })
        await casting.shutdown()
    }

    func testOldEngineKeyDoesNotEraseEndpoint() throws {
        let suite = "aw-legacy-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set("legacy", forKey: "aw.casting.engine")
        defaults.set("test-model", forKey: AppSettings.openAIModelKey)
        let settings = AppSettings(defaults: defaults)
        XCTAssertNil(defaults.object(forKey: "aw.casting.engine"))
        XCTAssertEqual(settings.openAIModel, "test-model")
        XCTAssertFalse(settings.castingEndpoint.configured)
    }
    func testEndpointIdentitySeparatesPathPortAndEffortWithoutExposingPath() {
        let urls = ["https://example.invalid/v1", "https://example.invalid/v2", "https://example.invalid:8080/v1"]
        let labels = urls.flatMap { url in
            [false, true].map { CastingEndpoint(baseURL: url, model: "same", lowEffort: $0).planLabel }
        }
        XCTAssertEqual(Set(labels).count, 6)
        XCTAssertFalse(labels.contains { $0.contains("/v") })
    }

    func testRerunHonorsScopeAndVersionChangesRequireReview() async throws {
        let tmp = try TempDir("aw-rerun")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(CastingFlowTests.book + "\n第二章 清晨\n“别走。”\n")
        let store = try await ProjectStore.open(url: url)
        let casting = CastingStore(store: store)
        let ch = try XCTUnwrap(store.chapters.first).id
        let other = try XCTUnwrap(store.chapters.last).id
        XCTAssertNotEqual(ch, other)
        await casting.start(engine: ScriptedCastingLlm(), label: "本机", secondsPerBatch: 1, scope: .chapters(chapterIds: [ch]))
        try await waitUntil("可重选") { casting.phase == .review }
        XCTAssertTrue(casting.canRerun(ch))
        XCTAssertFalse(casting.canRerun(other))
        let version = casting.reviewVersion
        await casting.rerun(ch, engine: ScriptedCastingLlm(), label: "本机")
        try await waitUntil("重选完成") { casting.phase == .review && casting.reviewVersion != version }
        let second = try await ProjectStore.open(url: url)
        try second.project.setSpokenText(id: XCTUnwrap(store.segments.last).id, text: "人工读法")
        let applied = await casting.apply()
        XCTAssertFalse(applied)
        XCTAssertEqual(casting.phase, .review)
        await casting.cancel()
    }

    func testSceneAuditionPlaysBeforeSecondRequestAndRefusesCloud() async throws {
        let engine = FakeEngine(delay: .milliseconds(140))
        let voice = VoicePreview { engine }
        let requests = ["旁白", "甲", "乙"].map {
            TtsRequest(text: $0, voiceId: VoiceCatalog.defaultID, language: "zh", seed: 1)
        }
        var cloud = requests[1]
        cloud.voiceId = "volc:remote"
        voice.audition([requests[0], cloud], key: "refused") { XCTFail("不允许云端试听") }
        XCTAssertNotNil(voice.errorText)
        XCTAssertEqual(engine.callCount, 0)
        var starts: [Int] = []
        voice.audition(requests, key: "a") { starts.append(engine.callCount) }
        try await waitUntil("三句播完", timeout: 6) { voice.loadingID == nil && voice.playingID == nil }
        XCTAssertNil(voice.errorText)
        XCTAssertEqual(engine.requests, requests)
        XCTAssertEqual(starts, [1])
        voice.audition(requests, key: "b") { XCTFail("已取消的试听不应启动") }
        voice.stop()
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertNil(voice.loadingID)
        XCTAssertNil(voice.playingID)
        XCTAssertEqual(engine.callCount, 3)
    }

    /// 试听文字统一截到 220 字（场景试听和疑点试听同一口径）；首场试听只在应用后的试听里记。
    func testAuditionTextLimitAndFirstSceneTiming() {
        let long = String(repeating: "长", count: 500)
        XCTAssertEqual(VoicePreview.auditionText(long).count, VoicePreview.auditionLimit)
        XCTAssertEqual(VoicePreview.auditionText("短句"), "短句")
        XCTAssertFalse(SceneAudition.recordsFirstScene(reviewing: true), "审核阶段的“确认 A 并试听”不算首场试听")
        XCTAssertTrue(SceneAudition.recordsFirstScene(reviewing: false))
    }

    // MARK: - 精修会话的界面同步

    private func openModel(_ tmp: TempDir, suite: String) async throws -> (AppModel, ProjectStore) {
        let settings = AppSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)), persist: false)
        settings.memoryLimitMB = 4_000
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        let engine = FakeEngine()
        let model = AppModel(settings: settings, recents: recents, client: nil,
                             configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        await model.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 4)))
        await model.renderer?.renderCurrentChapter()
        return (model, try XCTUnwrap(model.project, model.banner ?? "项目没有打开"))
    }

    /// edit → refresh：写库后界面上的句子、选中句、历史按钮都跟着更新；⌥⌘Z 走到撤销并恢复原样，
    /// 渲染器重启后云端暂停仍保留。
    func testEditReplayAndShortcutSyncTheStudio() async throws {
        let tmp = try TempDir("aw-refine-sync")
        let suite = "aw-refine-\(UUID().uuidString)"
        defer { UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite) }
        let (model, store) = try await openModel(tmp, suite: suite)
        defer { withExtendedLifetime(tmp) {} }
        let renderer = try XCTUnwrap(model.renderer)
        let session = EditingSession(store)
        await session.load()
        XCTAssertNil(session.history?.undo)
        let before = store.segments.count
        let target = try XCTUnwrap(session.selected).id
        store.editingSegmentID = target
        session.first = target

        await session.edit(model) { _ = try $0.insertParagraph(before: target, text: "插进来的一段。") }
        XCTAssertNil(session.message)
        XCTAssertGreaterThan(store.segments.count, before, "插入后界面的句子没刷新")
        XCTAssertTrue(store.segments.contains { $0.textRaw.contains("插进来的一段") })
        XCTAssertNotNil(session.history?.undo, "历史按钮没刷新")
        XCTAssertEqual(store.selectedSegmentID, session.current)
        XCTAssertNil(store.editingSegmentID)
        XCTAssertNil(session.first, "编辑后选区应清除")
        XCTAssertFalse(session.busy)

        renderer.handle([.cloudPaused(reason: .unavailable, detail: "测试", limitedRequests: 0)])
        let launches = renderer.launchCount
        let plain = await session.perform(KeyboardShortcut("z", modifiers: .command), model: model)
        XCTAssertFalse(plain, "普通 ⌘Z 不是精修历史命令")
        let undone = await session.perform(EditingSession.historyShortcut(redo: false), model: model)
        XCTAssertTrue(undone)
        XCTAssertEqual(store.segments.count, before, "撤销后界面没恢复")
        XCTAssertFalse(store.segments.contains { $0.textRaw.contains("插进来的一段") })
        XCTAssertNotNil(session.history?.redo)
        XCTAssertEqual(renderer.launchCount, launches + 1)
        XCTAssertNotNil(renderer.cloudPausedMessage, "撤销清掉了云端暂停")

        let redone = await session.perform(EditingSession.historyShortcut(redo: true), model: model)
        XCTAssertTrue(redone)
        XCTAssertTrue(store.segments.contains { $0.textRaw.contains("插进来的一段") })
        await model.closeProject()
    }

    /// 历史被清空的说明（EditStatus.notice）：撤销按钮没有可撤销时，提示里给出原因。
    func testHistoryNoticeExplainsMissingUndo() async throws {
        let tmp = try TempDir("aw-refine-notice")
        defer { withExtendedLifetime(tmp) {} }
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 2)))
        let session = EditingSession(store)
        await session.load()
        XCTAssertNil(session.history?.notice, "新项目没有说明")
        XCTAssertEqual(session.historyHelp(redo: false), "没有可撤销的操作")
        let revision = try XCTUnwrap(session.history).revision
        let notice = "‘更换默认声音’改动太多，无法撤销；之前的撤销记录也已清空"
        session.history = EditStatus(revision: revision, undo: nil, redo: nil, notice: notice)
        XCTAssertEqual(session.historyHelp(redo: false), notice)
        session.history = EditStatus(revision: revision, undo: "改读法", redo: nil, notice: nil)
        XCTAssertEqual(session.historyHelp(redo: false), "撤销改读法")
    }

    /// refresh：选中的句子被别处删掉后，回到本章第一句非标题句。
    func testRefreshFallsBackWhenSelectionDisappears() async throws {
        let tmp = try TempDir("aw-refine-refresh")
        let suite = "aw-refine-\(UUID().uuidString)"
        defer { UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite) }
        let (model, store) = try await openModel(tmp, suite: suite)
        defer { withExtendedLifetime(tmp) {} }
        let session = EditingSession(store)
        let rows = store.segments.filter { $0.kind == .narration }
        let victim = try XCTUnwrap(rows.last).id
        session.current = victim
        try store.project.removeSentence(id: victim, joinPrevious: false)
        await session.refresh(model)
        XCTAssertNotEqual(session.current, victim)
        XCTAssertEqual(session.current, store.segments.first { $0.kind != .heading }?.id)
        XCTAssertEqual(store.selectedSegmentID, session.current)
        await model.closeProject()
    }
}
