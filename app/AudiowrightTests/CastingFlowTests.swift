// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 选角、说话人、情绪、朗读模式、云端费用确认与被拦（真 Rust 核心 + 临时项目 + 假 TTS + 假 LLM）。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class CastingFlowTests: XCTestCase {
    static let book = """
    第一章 雨夜
    雨是从傍晚开始下的。
    “你来了。”林舟没有抬头。
    “你怎么知道我会来？”苏晚把伞靠在门边。
    窗外的梧桐叶被雨打得沙沙响。
    “这封信，你还留着。”苏晚说。
    他把信推到她面前。

    """

    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private var llm: any LlmEngine = ScriptedCastingLlm()
    private let secrets = MemoryCredentialStore()

    override func setUp() async throws {
        tmp = try TempDir("aw-casting-flow")
        suiteName = "aw-casting-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    private func open(_ text: String = CastingFlowTests.book, configure: (AppSettings) -> Void = { _ in }) async throws
        -> (AppModel, ProjectStore) {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        configure(settings)
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: secrets,
                         makeCastingEngine: { [unowned self] _ in llm }, makeEngine: { engine })
        model = m
        await m.open(url: try await tmp.createProject(text))
        let store = try XCTUnwrap(m.project, m.banner ?? "项目没有打开")
        return (m, store)
    }

    private func castAndApply(_ m: AppModel) async throws {
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("选角跑完") { casting.phase == .review }
        await m.applyCasting()
    }

    private static var volcPlain: String {
        voiceCatalog().first { $0.engine == .volc && !$0.supportsEmotion }!.id
    }

    // MARK: - 选角

    func testShelfReturnsToExistingBookAndCasting() async throws {
        let (model, store) = try await open()
        let casting = try XCTUnwrap(model.casting)
        let chapter = store.selectedChapterID
        XCTAssertEqual(NavItem.allCases.map(\.destination), [.shelf, .voices, .assets])
        model.go(.voices)
        model.showQueue = true
        model.go(.shelf)
        XCTAssertFalse(model.showQueue)
        model.openFromShelf(try XCTUnwrap(model.recents.items.first))
        XCTAssertEqual(model.nav, .studio)
        XCTAssertTrue(model.casting === casting)
        XCTAssertTrue(model.project === store)
        XCTAssertEqual(store.selectedChapterID, chapter)
    }

    /// 审核时听到的声音就是应用后写入的声音，拒绝角色、声音库换了顺序也一样。
    func testAppliedVoicesMatchAudition() async throws {
        let (m, store) = try await open()
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("选角跑完") { casting.phase == .review }
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音库"))
        for i in 1...3 {
            _ = try vault.save(name: "声音\(i)", language: "zh", source: "录音.wav", original: Data("录音\(i)".utf8),
                               pcm: Data(repeating: UInt8(0x3c + i), count: 9600), transcript: "雨夜",
                               consent: .authorized(owner: "李", license: "测试", proof: Data("授权".utf8)))
        }
        let records = try vault.list().sorted { $0.id > $1.id }
        VoiceCatalog.update(records)
        defer { VoiceCatalog.update([]) }
        let names = ["林舟", "苏晚"]
        let heard = casting.auditionVoices(for: names)
        XCTAssertEqual(Set(heard.values).count, 2)
        XCTAssertTrue(heard.values.allSatisfy { $0.hasPrefix("clone:") })
        VoiceCatalog.update(records.reversed())
        XCTAssertEqual(casting.auditionVoices(for: names), heard, "刷新声音库不能换掉已经听过的声音")
        await m.applyCasting(vault: vault)
        XCTAssertEqual(casting.phase, .idle, casting.error ?? "")
        for name in names {
            XCTAssertEqual(store.characters.first { $0.name == name }?.voiceId, heard[name], name)
        }
    }

    func testRejectedRoleDoesNotOccupyVoice() async throws {
        let (m, _) = try await open()
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("选角跑完") { casting.phase == .review }
        let first = try XCTUnwrap(casting.review?.characters.first { $0.existingId == nil }?.name)
        let other = first == "林舟" ? "苏晚" : "林舟"
        let pool = ["clone:a", "clone:b"].map(plainVoice)
        XCTAssertEqual(casting.auditionVoices(for: [other], fixed: pool), [other: "clone:b"])
        casting.toggleReject(first)
        XCTAssertEqual(casting.auditionVoices(for: [other], fixed: pool), [other: "clone:a"])
    }

    /// 听过之后声音库又多了声音，应用时仍配听过的那个。
    func testHeardVoiceSurvivesLibraryGrowth() async throws {
        let (m, _) = try await open()
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("选角跑完") { casting.phase == .review }
        let small = [plainVoice("clone:m")]
        let heard = casting.auditionVoices(for: ["林舟"], fixed: small)
        XCTAssertEqual(heard, ["林舟": "clone:m"])
        casting.hear(heard)
        let grown = ["clone:a", "clone:b", "clone:m"].map(plainVoice)
        let voices = casting.auditionVoices(for: ["林舟", "苏晚"], fixed: grown)
        XCTAssertEqual(voices["林舟"], "clone:m")
        XCTAssertNotEqual(voices["苏晚"], "clone:m")
    }

    /// 云端声音不能在本机试听：另挑一个代读，而不是变成旁白的声音。
    func testCloudRoleIsAuditionedWithAStandInAfterApply() async throws {
        let (m, store) = try await open()
        try await castAndApply(m)
        let casting = try XCTUnwrap(m.casting)
        let role = try XCTUnwrap(store.characters.first { !$0.isNarrator })
        await store.setCharacterVoice(role.id, Self.volcPlain)
        let voices = casting.auditionVoices(for: [role.name], fixed: [plainVoice("clone:a")])
        XCTAssertEqual(voices, [role.name: "clone:a"])
    }

    // MARK: - 离开页面

    func testRecordingBlocksLeavingAndDraftSurvives() async throws {
        let (m, _) = try await open()
        m.go(.voices)
        let studio = m.voiceStudio
        studio.draft.name = "小雨"
        studio.recorder.start(.sample)
        for leave in [{ m.go(.shelf) }, { m.openSettings() }, { m.beginImport() }] {
            m.banner = nil
            leave()
            XCTAssertEqual(m.nav, .voices)
            XCTAssertNil(m.sheet)
            XCTAssertNotNil(m.banner, "要说明为什么不能离开")
        }
        studio.recorder.discard()
        m.go(.shelf)
        XCTAssertEqual(m.nav, .shelf)
        m.go(.voices)
        XCTAssertTrue(m.voiceStudio === studio)
        XCTAssertEqual(m.voiceStudio.draft.name, "小雨")
    }

    func testOpeningAnotherBookAsksAboutMixDrafts() async throws {
        let (m, store) = try await open()
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try TestSound.add(to: store, at: try XCTUnwrap(store.segments.first?.id), name: "甲")
        let session = MixSession(store: store, chapter: chapter)
        await session.reload()
        m.mixSession = session
        let clip = try XCTUnwrap(session.clips.first)
        var draft = session.draft(for: clip)
        draft.settings.gainDb = -20
        session.keep(draft, for: clip)

        var moved = 0
        m.leaveMix { moved += 1 }
        XCTAssertEqual(moved, 0, "有未应用的修改时先问")
        XCTAssertNotNil(m.mixExit)
        m.mixExit = nil
        XCTAssertEqual(session.drafts.count, 1, "取消后修改还在")

        m.leaveMix { moved += 1 }
        await m.finishMixExit(try XCTUnwrap(m.mixExit), applying: true)
        XCTAssertEqual(moved, 1)
        XCTAssertNil(m.mixExit)
        XCTAssertEqual(try store.project.mixClips(chapterId: chapter).first?.settings.gainDb, -20)

        let applied = try XCTUnwrap(session.clips.first)
        draft = session.draft(for: applied)
        draft.settings.pan = 1
        session.keep(draft, for: applied)
        m.leaveMix { moved += 1 }
        await m.finishMixExit(try XCTUnwrap(m.mixExit), applying: false)
        XCTAssertEqual(moved, 2)
        XCTAssertTrue(session.drafts.isEmpty)
        XCTAssertEqual(try store.project.mixClips(chapterId: chapter).first?.settings.pan, applied.settings.pan)

        session.busy = true
        m.leaveMix { moved += 1 }
        XCTAssertEqual(moved, 2, "正在写入或导出时不换书")
        XCTAssertNotNil(m.banner)
        session.busy = false

        let token = CancelToken()
        session.cancellation = token
        await m.closeProject()
        XCTAssertTrue(token.isCancelled(), "关闭项目要取消分轨导出")
    }

    func testCastingRunsToReviewAndApplySwitchesToMulti() async throws {
        let (m, store) = try await open()
        XCTAssertEqual(store.narrationMode, .single)
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        try await waitUntil("待审核") { casting.phase == .review }
        let review = try XCTUnwrap(casting.review)
        XCTAssertEqual(Set(review.characters.filter { $0.existingId == nil }.map(\.name)), ["林舟", "苏晚"])
        XCTAssertEqual(m.renderer?.state == .paused, false, "选角结束后渲染器应继续")
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音库"))
        let saved = try vault.save(name: "小雨", language: "zh", source: "录音.wav", original: Data("录音".utf8),
                                   pcm: Data(repeating: 0x3e, count: 9600), transcript: "雨夜",
                                   consent: .authorized(owner: "李", license: "测试", proof: Data("授权".utf8)))
        await casting.refreshPreview()
        let lines = try store.project.segments(chapterId: XCTUnwrap(store.selectedChapterID), offset: 0, limit: 100)
        let preview = try XCTUnwrap(lines.first { casting.previewSpeaker($0) == "林舟" })
        casting.toggleReject("林舟")
        XCTAssertNil(casting.previewSpeaker(preview))
        await m.applyCasting(vault: vault)
        XCTAssertEqual(casting.phase, .idle)
        XCTAssertEqual(store.narrationMode, .multi)
        XCTAssertEqual(store.characters.first { $0.name == "苏晚" }?.voiceId, saved.id)
        XCTAssertNil(casting.previewSpeaker(preview))
        let url = store.url
        await m.closeProject()
        await m.open(url: url)
        XCTAssertEqual(m.project?.characters.first { $0.name == "苏晚" }?.voiceId, saved.id)
        XCTAssertFalse(store.characters.contains { $0.name == "林舟" })
    }

    func testRendererPausedWhileCastingRunsAndResumesOnPause() async throws {
        llm = ScriptedCastingLlm(holdAfter: 0)
        let (m, _) = try await open()
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        XCTAssertEqual(casting.phase, .running)
        XCTAssertEqual(m.renderer?.state, .paused)
        casting.pause()
        try await waitUntil("选角暂停") { if case .paused = casting.phase { true } else { false } }
        try await waitUntil("渲染器继续") { m.renderer?.state != .paused }
        // 续跑换一个不卡的引擎
        llm = ScriptedCastingLlm()
        await m.resumeCasting()
        try await waitUntil("续跑到待审核") { casting.phase == .review }
    }

    func testCancelPausedCastingDiscardsDraft() async throws {
        llm = ScriptedCastingLlm(holdAfter: 0)
        let (m, _) = try await open()
        await m.beginCasting()
        let casting = try XCTUnwrap(m.casting)
        casting.pause()
        try await waitUntil("选角暂停") { if case .paused = casting.phase { true } else { false } }
        await casting.cancel()
        XCTAssertEqual(casting.phase, .idle)
        await casting.load()
        XCTAssertEqual(casting.phase, .idle)
    }

    func testOpenAICastingAsksConsentPerHost() async throws {
        let (m, store) = try await open { s in
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        await m.beginCasting()
        XCTAssertEqual(m.castingConsentHost, "llm.example.com")
        XCTAssertEqual(m.casting?.phase, .idle, "确认前不发送")
        await m.confirmCastingConsent()
        XCTAssertEqual(store.castingConsentHost, "https://llm.example.com:443", "按完整来源记下")
        try await waitUntil("确认后开始") { m.casting?.phase == .review }
        await m.casting?.cancel()
        // 换了地址要重新确认
        m.settings.openAIBaseURL = "https://other.example.org/v1"
        await m.beginCasting()
        XCTAssertEqual(m.castingConsentHost, "other.example.org")
    }

    /// 单章发送固定弹窗打开时的章节，且同意本章不自动授权后续请求。
    func testChapterConsentKeepsOriginalChapterAndDoesNotAuthorizeBook() async throws {
        let text = Self.book + "\n" + Self.book.replacingOccurrences(of: "第一章", with: "第二章")
        let (m, store) = try await open(text) { s in
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        let casting = try XCTUnwrap(m.casting)
        let first = try XCTUnwrap(store.selectedChapter)
        let second = try XCTUnwrap(store.chapters.first { $0.id != first.id && $0.kind == .body })
        casting.chapterOnly = true
        await m.beginCasting()
        XCTAssertEqual(m.castingConsent?.scope, .chapters(chapterIds: [first.id]))
        casting.chapterOnly = false
        await store.selectChapter(second.id)
        await m.confirmCastingConsent()
        try await waitUntil("本章待审核") { casting.phase == .review && casting.review != nil }
        await m.applyCasting()
        let original = try store.project.segments(chapterId: first.id, offset: 0, limit: 100)
        let other = try store.project.segments(chapterId: second.id, offset: 0, limit: 100)
        let narrator = try XCTUnwrap(store.characters.first { $0.isNarrator })
        let lin = try XCTUnwrap(store.characters.first { $0.name == "林舟" })
        XCTAssertTrue(original.contains { $0.kind == .dialogue && $0.characterId == lin.id })
        let untouched = other.filter { $0.kind == .dialogue }
        XCTAssertFalse(untouched.isEmpty)
        XCTAssertTrue(untouched.allSatisfy { $0.characterId == narrator.id })
        XCTAssertNil(store.castingConsentHost)
        await m.beginCasting()
        XCTAssertEqual(m.castingConsent?.scope, .book)
        m.declineCastingConsent()
        XCTAssertNil(m.castingConsent)
    }

    func testExplicitBookConsentFromChapterKeepsCurrentRequestNarrow() async throws {
        let text = Self.book + "\n" + Self.book.replacingOccurrences(of: "第一章", with: "第二章")
        let (m, store) = try await open(text) { s in
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        let casting = try XCTUnwrap(m.casting)
        let first = try XCTUnwrap(store.selectedChapterID)
        casting.chapterOnly = true
        await m.beginCasting()
        let request = try XCTUnwrap(m.castingConsent)
        XCTAssertEqual(request.onceTitle, "仅确认本章")
        await m.confirmCastingConsent(id: request.id, rememberForBook: true)
        try await waitUntil("本章待审核") { casting.phase == .review }
        XCTAssertEqual(try store.project.castingJob()?.scope, .chapters(chapterIds: [first]))
        XCTAssertEqual(store.castingConsentHost, "https://llm.example.com:443")
        await casting.cancel()
        casting.chapterOnly = false
        await m.beginCasting()
        XCTAssertNil(m.castingConsent, "明确选择整书沿用后才不再询问")
        try await waitUntil("全书选角已开始") { casting.isRunning || casting.phase == .review }
        await casting.cancel()
        try await waitUntil("选角已取消") { casting.phase == .idle }
        m.settings.openAIModel = "m2"
        await m.beginCasting()
        XCTAssertEqual(m.castingConsent?.scope, .book, "换模型要重新确认")
        m.declineCastingConsent()
        XCTAssertNil(m.castingConsent)
    }

    func testChapterConsentRejectsMissingChapterAndChangedEndpoint() async throws {
        let (m, store) = try await open { s in
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        let casting = try XCTUnwrap(m.casting)
        casting.chapterOnly = true
        let selected = try XCTUnwrap(store.selectedChapterID)
        store.selectedChapterID = nil
        await m.beginCasting()
        XCTAssertNil(m.castingConsentHost)
        XCTAssertNotNil(casting.error)
        store.selectedChapterID = selected
        await m.beginCasting()
        XCTAssertNotNil(m.castingConsentHost)
        m.settings.openAIBaseURL = "https://other.example.org/v1"
        await m.confirmCastingConsent()
        XCTAssertNil(store.castingConsentHost)
        XCTAssertNil(m.castingConsent)
        XCTAssertEqual(casting.phase, .idle)
    }

    /// 补选沿用同一任务，未改章不重发，失效的人工纠正不带到新的草稿。
    func testRecastBeforeApplyPreservesCleanChapter() async throws {
        let text = Self.book + "\n" + Self.book.replacingOccurrences(of: "第一章", with: "第二章")
        let engine = ScriptedCastingLlm()
        llm = engine
        let (m, store) = try await open(text)
        let casting = try XCTUnwrap(m.casting)
        await m.beginCasting()
        try await waitUntil("待审核") { casting.phase == .review && casting.review != nil }
        XCTAssertTrue(casting.redoChapters.isEmpty)
        XCTAssertNil(casting.redoNotice)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let first = try XCTUnwrap(casting.risks.first { $0.chapterId == chapter })
        let other = try XCTUnwrap(casting.risks.first { $0.chapterId != chapter })
        casting.correct(first, to: "苏晚")
        casting.correct(other, to: "林舟")
        let before = engine.callCount
        let line = try XCTUnwrap(store.segments.first { $0.kind == .narration })
        let edited = await store.updateText(line.id, "苏晚说。")
        XCTAssertTrue(edited)
        await casting.refreshRedoChapters()
        XCTAssertEqual(casting.redoChapters, [chapter])
        XCTAssertNotNil(casting.redoNotice)
        XCTAssertFalse(casting.risks.contains { $0.chapterId == chapter })
        XCTAssertTrue(first.segmentIds.allSatisfy { casting.corrections[$0] == nil })
        XCTAssertTrue(other.segmentIds.allSatisfy { casting.corrections[$0] == "林舟" })
        await m.applyCasting()
        XCTAssertNil(casting.lastApplied)
        XCTAssertEqual(store.narrationMode, .single)
        await m.resumeCasting()
        try await waitUntil("只补选改过的章") { casting.phase == .review && casting.redoChapters.isEmpty }
        XCTAssertEqual(engine.callCount - before, 2)
        XCTAssertEqual(try store.project.castingJob()?.scope, .book)
        XCTAssertTrue(other.segmentIds.allSatisfy { casting.corrections[$0] == "林舟" })
        await m.applyCasting()
        XCTAssertEqual(casting.phase, .idle)
        XCTAssertEqual(store.narrationMode, .multi)
        for id in other.segmentIds { XCTAssertTrue(try store.project.segment(id: id).speakerLocked) }
    }

    /// 另一窗口在面板刷新后改章，补选前须再核对，旧纠正不能按复用的句子 ID 重新落锁。
    func testRecastDropsCorrectionWhenAnotherChapterChangesAfterRefresh() async throws {
        let text = Self.book + "\n" + Self.book.replacingOccurrences(of: "第一章", with: "第二章")
        let (m, store) = try await open(text)
        let casting = try XCTUnwrap(m.casting)
        await m.beginCasting()
        try await waitUntil("待审核") { casting.phase == .review }
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let other = try XCTUnwrap(casting.risks.first { $0.chapterId != chapter })
        casting.correct(other, to: "林舟")
        let line = try XCTUnwrap(store.segments.first { $0.kind == .narration })
        _ = await store.updateText(line.id, "苏晚说。")
        await casting.refreshRedoChapters()
        XCTAssertEqual(casting.redoChapters, [chapter])
        XCTAssertFalse(casting.corrections.isEmpty)
        let editor = try Project.open(path: store.url.path)
        let lines = try editor.segments(chapterId: other.chapterId, offset: 0, limit: 100)
        let tag = try XCTUnwrap(lines.first { $0.kind == .narration })
        _ = try editor.updateSegmentText(id: tag.id, newRaw: "苏晚说。")
        await m.resumeCasting()
        try await waitUntil("两章都已重选") { casting.phase == .review && casting.redoChapters.isEmpty }
        XCTAssertTrue(casting.corrections.isEmpty)
    }

    // MARK: - 说话人与情绪

    func testSetSpeakerLocksAndBulkReassign() async throws {
        let (m, store) = try await open()
        try await castAndApply(m)
        let lin = try XCTUnwrap(store.characters.first { $0.name == "林舟" })
        let su = try XCTUnwrap(store.characters.first { $0.name == "苏晚" })
        let dialogue = store.segments.filter { $0.kind == .dialogue }
        XCTAssertGreaterThanOrEqual(dialogue.count, 3)
        let first = dialogue[0]
        await store.setSpeaker(first.id, to: su.id)
        XCTAssertEqual(store.segment(first.id)?.characterId, su.id)
        XCTAssertEqual(store.segment(first.id)?.speakerLocked, true)
        // 本章判给苏晚的改给林舟：锁定的那句不动
        _ = await store.reassignInChapter(from: su.id, to: lin.id)
        XCTAssertEqual(store.segment(first.id)?.characterId, su.id)
        XCTAssertTrue(store.segments.filter { $0.kind == .dialogue && $0.id != first.id }
            .allSatisfy { $0.characterId == lin.id })
    }

    func testEmotionDisabledReasons() async throws {
        let (m, store) = try await open()
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        XCTAssertEqual(store.emotionDisabledReason(line), "单人模式不带情绪")
        try await castAndApply(m)
        let fresh = try XCTUnwrap(store.segment(line.id))
        XCTAssertNil(store.emotionDisabledReason(fresh))
        await store.setVoiceOverride(line.id, Self.volcPlain)
        let overridden = try XCTUnwrap(store.segment(line.id))
        XCTAssertEqual(store.effectiveVoice(overridden), Self.volcPlain)
        XCTAssertEqual(store.emotionDisabledReason(overridden), "此声音不支持情绪")
        await store.setEmotion(line.id, .angry, intensity: 0.9)
        XCTAssertEqual(store.segment(line.id)?.emotion, .angry)
    }

    func testNarrationModeSwitchRestartsRenderer() async throws {
        let (m, store) = try await open()
        try await waitUntil("台词先合成好") {
            store.segments.filter { $0.kind == .dialogue }.allSatisfy { $0.status == .ready }
        }
        let launches = m.renderer?.launchCount ?? 0
        m.renderer?.pause()
        await m.setNarrationMode(.multi)
        XCTAssertEqual(store.narrationMode, .multi)
        XCTAssertEqual(m.renderer?.launchCount, launches + 1, "切模式要重启渲染器")
        XCTAssertTrue(store.segments.filter { $0.kind == .dialogue }.allSatisfy { $0.status == .stale },
                      "切模式后台词过时")
        await m.setNarrationMode(.single)
        XCTAssertEqual(store.narrationMode, .single)
    }

    // MARK: - 云端

    func testGenerateBookAsksCostWhenCloudVoicesUsable() async throws {
        try secrets.setSecret("app", name: CredentialName.volcAppID)
        try secrets.setSecret("tok", name: CredentialName.volcToken)
        let (m, store) = try await open { s in
            s.volcEndpoint = "https://tts.example.com/api"
            s.cloudSpendLimitMicro = 100_000_000
        }
        m.renderer?.pause()
        await m.setNarrationMode(.multi)
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        await store.setVoiceOverride(line.id, Self.volcPlain)
        await m.generateBook()
        let estimate = try XCTUnwrap(m.costConfirm)
        XCTAssertEqual(estimate.segments, 1)
        XCTAssertGreaterThan(estimate.costMicroYuan, 0)
        // 只用本机：云端句不会合成，不弹费用确认
        m.costConfirm = nil
        m.settings.localOnly = true
        await m.generateBook()
        XCTAssertNil(m.costConfirm)
    }

    func testCloudBlockedBannerAndReplaceWithLocal() async throws {
        let (m, store) = try await open()
        await m.setNarrationMode(.multi)
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        await store.setVoiceOverride(line.id, Self.volcPlain)
        await m.renderer?.enqueueBook()
        let renderer = try XCTUnwrap(m.renderer)
        try await waitUntil("云端被拦") { renderer.cloudBlock != nil }
        XCTAssertGreaterThan(renderer.cloudBlock?.segments ?? 0, 0)
        XCTAssertEqual(renderer.state, .paused, "被拦后显示已暂停")
        await m.replaceCloudVoices()
        XCTAssertNil(renderer.cloudBlock)
        XCTAssertNotEqual(renderer.state, .paused, "换成本机声音后接着合成")
        let left = try await Task.detached { [project = store.project] in try project.cloudVoicesInUse() }.value
        XCTAssertTrue(left.isEmpty)
        XCTAssertEqual(store.segment(line.id)?.voiceOverride.map { $0.hasPrefix("volc:") }, false)
    }

    func testLocalSubstituteMatchesGender() {
        let female = voiceCatalog().first { $0.engine == .volc && $0.gender == .female }!
        let pick = RenderController.localSubstitute(for: female.id, language: "zh")
        let info = voiceCatalog().first { $0.id == pick }
        XCTAssertEqual(info?.engine, .local)
        XCTAssertEqual(info?.gender, .female)
    }
}
