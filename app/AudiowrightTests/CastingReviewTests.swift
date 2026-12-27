// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class CastingReviewTests: XCTestCase {
    func testRiskCorrectionCanBeUndoneThenLockedAcrossReopen() async throws {
        let tmp = try TempDir("aw-casting-risks")
        let url = try await tmp.createProject(CastingFlowTests.book)
        let store = try await ProjectStore.open(url: url)
        let casting = CastingStore(store: store)
        await casting.start(engine: ScriptedCastingLlm(), label: "测试", secondsPerBatch: 1)
        try await waitUntil("待复核") { casting.phase == .review }
        XCTAssertEqual(casting.metrics?.rosterRequests, 1)
        XCTAssertEqual(casting.batches.count, 1)
        XCTAssertEqual(casting.batches.first?.completed, true)
        XCTAssertEqual(casting.metrics?.lineRequests, 1)
        let risk = try XCTUnwrap(casting.risks.first)
        let id = try XCTUnwrap(risk.segmentIds.first)
        let other = try XCTUnwrap(casting.availableSpeakers.first { $0 != risk.speaker })
        await casting.locate(risk)
        XCTAssertEqual(store.selectedSegmentID, id)
        XCTAssertEqual(store.scrollRequest, id)
        casting.correct(risk, to: other)
        casting.toggleReject(other)
        XCTAssertFalse(casting.rejected.contains(other))
        casting.correct(risk, to: nil)
        XCTAssertTrue(casting.corrections.isEmpty)
        casting.correct(risk, to: other)
        let applied = await casting.apply()
        XCTAssertTrue(applied, casting.error ?? "")
        XCTAssertTrue(casting.corrections.isEmpty && casting.risks.isEmpty)
        let reopened = try await ProjectStore.open(url: url)
        let target = try XCTUnwrap(reopened.characters.first { $0.name == other })
        for key in risk.segmentIds {
            let segment = try reopened.project.segment(id: key)
            XCTAssertTrue(segment.speakerLocked)
            XCTAssertEqual(segment.characterId, target.id)
        }
        await casting.shutdown()
        withExtendedLifetime(tmp) {}
    }

    /// 疑点里自己新增“系统”：可以试听、可以撤销，应用后建成角色、配上听过的声音并锁定台词。
    func testAddedCharacterIsUsedForRiskAndAppliedWithVoice() async throws {
        let tmp = try TempDir("aw-casting-added")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(CastingFlowTests.book)
        let store = try await ProjectStore.open(url: url)
        let casting = CastingStore(store: store)
        await casting.start(engine: ScriptedCastingLlm(), label: "测试", secondsPerBatch: 1)
        try await waitUntil("待复核") { casting.phase == .review }
        let risk = try XCTUnwrap(casting.risks.first)
        for bad in ["  ", "旁白", try XCTUnwrap(casting.review?.characters.first?.name)] {
            let reason = await casting.addSpeaker(bad, gender: .unknown, age: .unknown, for: risk)
            XCTAssertNotNil(reason, bad)
        }
        XCTAssertTrue(casting.added.isEmpty && casting.corrections.isEmpty)

        let first = await casting.addSpeaker(" 系统 ", gender: .female, age: .adult, for: risk)
        XCTAssertNil(first)
        XCTAssertTrue(casting.availableSpeakers.contains("系统"))
        XCTAssertEqual(casting.addedLineCount("系统"), risk.segmentIds.count)
        let again = await casting.addSpeaker("系统", gender: .female, age: .adult, for: risk)
        XCTAssertNotNil(again, "重名要说明")
        casting.correct(risk, to: nil)
        XCTAssertTrue(casting.added.isEmpty, "没有台词用它就去掉")
        XCTAssertFalse(casting.availableSpeakers.contains("系统"))

        _ = await casting.addSpeaker("系统", gender: .female, age: .adult, for: risk)
        let voices = ["clone:a", "clone:b", "clone:c", "clone:d"].map(plainVoice)
        XCTAssertTrue(casting.auditionVoices(for: ["系统"], fixed: voices)["系统"]?.hasPrefix("clone:") == true)
        casting.acceptAll()
        let applied = await casting.apply()
        XCTAssertTrue(applied, casting.error ?? "")
        XCTAssertTrue(casting.added.isEmpty)
        let reopened = try await ProjectStore.open(url: url)
        let system = try XCTUnwrap(reopened.characters.first { $0.name == "系统" })
        XCTAssertEqual(system.gender, .female)
        for id in risk.segmentIds {
            let line = try reopened.project.segment(id: id)
            XCTAssertEqual(line.characterId, system.id)
            XCTAssertTrue(line.speakerLocked)
        }
        await casting.shutdown()
    }

    func testAmbiguousMergesRequireExplicitDirection() async throws {
        let tmp = try TempDir("aw-casting-merges")
        let store = try await ProjectStore.open(url: tmp.createProject(CastingFlowTests.book))
        let casting = CastingStore(store: store)
        let roles = ["张三", "张三丰", "张三顺"].map {
            ScriptedCastingLlm.Role(name: $0, gender: "male", age: "adult", description: "")
        }
        await casting.start(engine: ScriptedCastingLlm(roles: roles), label: "测试", secondsPerBatch: 1)
        try await waitUntil("检查建议") { casting.phase == .review }
        let merges = try XCTUnwrap(casting.review?.mergeSuggestions.filter { $0.from == "张三" })
        XCTAssertEqual(merges.count, 2)
        let local = casting.auditionVoices(for: ["张三", "张三丰"], fixed: ["clone:a", "clone:b"].map(plainVoice))
        XCTAssertEqual(Set(local.values).count, 2)
        XCTAssertTrue(local.values.allSatisfy { $0.hasPrefix("clone:") })
        casting.toggleProhibition(merges[0])
        casting.toggleMerge(merges[0])
        XCTAssertFalse(casting.acceptedMerges.contains(merges[0]))
        casting.toggleProhibition(merges[0])
        casting.acceptAll()
        XCTAssertTrue(casting.acceptedMerges.isEmpty)
        for merge in merges {
            casting.toggleMerge(merge)
            XCTAssertEqual(casting.acceptedMerges, [merge])
        }
        casting.toggleReject("张三")
        XCTAssertTrue(casting.acceptedMerges.isEmpty)
        casting.toggleReject("张三")

        // 把台词改给“张三”会取消“张三并进…”的合并：要明确说出来，不能悄悄取消
        let merge = merges[0]
        casting.toggleMerge(merge)
        XCTAssertNil(casting.mergeNotice)
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        let risk = CastingRisk(chapterId: line.chapterId, chapterEpoch: 0, chapter: "", segmentIds: [line.id], text: line.textRaw,
                               before: "", after: "", speaker: nil, suggestion: nil, reason: "", minor: false)
        casting.correct(risk, to: "张三")
        XCTAssertTrue(casting.acceptedMerges.isEmpty)
        XCTAssertEqual(casting.mergeNotice, "已取消“张三”并入“\(merge.into)”的合并，因为你把台词改给了“张三”")
        casting.correct(risk, to: nil)
        XCTAssertNil(casting.mergeNotice, "撤销纠正后提示消失")
        await casting.cancel()
        XCTAssertEqual(casting.phase, .idle)
        withExtendedLifetime(tmp) {}
    }

    /// I-2：两边显示名相同时标出章节与批次（章号按章节表的顺序，批次从 1 数），并区分已有角色与同章较早的称谓。
    func testSameNameMergesShowChapterAndBatch() {
        func character(_ name: String, _ display: String, existing: Int64? = nil) -> ReviewCharacter {
            ReviewCharacter(name: name, displayName: display, aliases: [], gender: .male, age: .adult, description: "",
                            existingId: existing, lineCount: 1, sampleSegmentId: nil)
        }
        func chapter(_ id: Int64, _ idx: UInt32) -> ChapterInfo {
            ChapterInfo(id: id, volumeId: nil, idx: idx, title: "", displayTitle: "", kind: .body, narrate: true,
                        charCount: 0, estDurationMs: 0, segmentCount: 0)
        }
        let chapters = (0..<12).map { chapter(Int64(100 + $0), UInt32($0)) }
        let names = ReviewNames([character("师父〔111-2〕", "师父"), character("师父〔111-0〕", "师父"),
                                 character("师父", "师父", existing: 7)], chapters: chapters)
        XCTAssertEqual(names.merge(MergeSuggestion(from: "师父〔111-2〕", into: "师父")),
                       "第 12 章第 3 批的“师父”并进已有角色“师父”")
        XCTAssertEqual(names.merge(MergeSuggestion(from: "师父〔111-2〕", into: "师父〔111-0〕")),
                       "第 12 章第 3 批的“师父”并进第 12 章第 1 批的“师父”")
        XCTAssertNotEqual(names.merge(MergeSuggestion(from: "师父〔111-2〕", into: "师父")),
                          names.merge(MergeSuggestion(from: "师父〔111-0〕", into: "师父")), "两行文字必须能分清")
        XCTAssertEqual(names.merge(MergeSuggestion(from: "老林", into: "林舟")), "把“老林”并进“林舟”")
    }

    /// I-2：M2 的“师父”在同一章里隔批出现三次，工程里已有永久角色“师父”。
    /// 每个局部称谓只有一个去向，“全部应用”一键全部合并，应用后只剩已有的“师父”。
    func testRepeatedLocalTitleMergesWithAcceptAll() async throws {
        let tmp = try TempDir("aw-casting-master")
        defer { withExtendedLifetime(tmp) {} }
        var text = "第一章 开始\n"
        for who in ["师父", "徒弟", "师父", "徒弟", "师父"] {
            for i in 0..<40 { text += "\(who)说：“\(who)第\(i)句。”\n" }
        }
        let url = try await tmp.createProject(text)
        let existing = try Project.open(path: url.path).addCharacter(name: "师父", gender: .male, age: .adult)
        let store = try await ProjectStore.open(url: url)
        let casting = CastingStore(store: store)
        await casting.start(engine: MasterTitleLlm(), label: "测试", secondsPerBatch: 1)
        try await waitUntil("准备审核", timeout: 60) { casting.phase == .review }
        let review = try XCTUnwrap(casting.review)
        let locals = review.characters.filter { $0.name.hasPrefix("师父〔") }.map(\.name)
        XCTAssertGreaterThanOrEqual(locals.count, 2, "\(review.characters.map(\.name))")
        for from in locals {
            XCTAssertEqual(review.mergeSuggestions.filter { $0.from == from }.map(\.into), ["师父"], "\(review.mergeSuggestions)")
        }
        let lines = Set(review.mergeSuggestions.map { casting.reviewNames.merge($0) })
        XCTAssertEqual(lines.count, review.mergeSuggestions.count, "每行文字都不一样：\(lines)")
        XCTAssertEqual(casting.safeMerges, Set(review.mergeSuggestions), "全部应用不跳过")
        casting.acceptAll()
        XCTAssertEqual(casting.acceptedMerges, Set(review.mergeSuggestions))
        let applied = await casting.apply()
        XCTAssertTrue(applied, casting.error ?? "")
        let masters = store.characters.filter { !$0.isNarrator && $0.name == "师父" }
        XCTAssertEqual(masters.map(\.id), [existing])
        await casting.shutdown()
    }

    /// 审核界面显示 displayName；局部称谓（内部键带〔章-批〕）并进同名角色时说明清楚，决定仍用内部键。
    /// 上千个角色时只直接列出常见的；选人列表按台词数排，能搜索。
    func testLibraryFiltersWholeBookAndNamesCanBeSearched() {
        func character(_ name: String, _ lines: UInt32, display: String? = nil, existing: Int64? = nil) -> ReviewCharacter {
            ReviewCharacter(name: name, displayName: display ?? name, aliases: [], gender: .male, age: .adult, description: "",
                            existingId: existing, lineCount: lines, sampleSegmentId: nil)
        }
        let all = [character("陈伶", 900), character("路人甲", 1), character("旧角色", 2, existing: 3),
                   character("男人〔5-0〕", 30, display: "男人"), character("男人〔6-0〕", 4, display: "男人")]
        let rows = ReviewRows(CastingReview(characters: all, mergeSuggestions: [], doubtfulMerges: [], unknownLines: 0), chapters: [])
        XCTAssertEqual(rows.shared, [MergeSuggestion(from: "男人〔6-0〕", into: "男人〔5-0〕")])

        func role(_ id: Int64, _ name: String, _ lines: UInt32, narrator: Bool = false, aliases: [String] = []) -> CharacterInfo {
            CharacterInfo(id: id, name: name, aliases: aliases, gender: .unknown, age: .unknown, description: "",
                          isNarrator: narrator, voiceId: nil, lineCount: lines, avgConfidence: nil)
        }
        let old = role(3, "旧角色", 2, aliases: ["老九"]), narrator = role(1, "旁白", 0, narrator: true)
        let library = CastLibrary(characters: [narrator, old], review: all)
        XCTAssertEqual(library.matching(.all).map(\.name), ["旁白", "陈伶", "男人", "男人", "旧角色", "路人甲"],
                       "旁白最前，其余按台词多少；书里已有的不重复列")
        XCTAssertEqual(library.matching(.main).map(\.name), ["旁白", "陈伶"])
        XCTAssertEqual(library.matching(.minor).map(\.name), ["旧角色", "路人甲"])
        XCTAssertEqual(library.matching(.shared).map(\.name), ["男人", "男人"])
        XCTAssertEqual(library.matching(.all, "老九").map(\.name), ["旧角色"], "别名也能搜到")

        // 本章角色：只数当前章，未知的审核名不列
        let drafted = ChapterRole.drafted(["陈伶", "旧角色", "老九", "没有这个人"]) { name in
            name == "老九" || name == "旧角色" ? .role(old) : rows.character(name).map(CastEntry.found)
        }
        XCTAssertEqual(drafted.map(\.entry), [.role(old), .found(all[0])])
        XCTAssertEqual(drafted.map(\.lines), [2, 1])
        XCTAssertEqual(ChapterRole.applied([3: 5, 99: 1]) { $0 == 3 ? old : nil }.map(\.lines), [5], "已删除的角色不列")

        let choices = ["小陈", "陈伶", "韩蒙"].map { NameChoice(id: $0, name: $0) }
        XCTAssertEqual(NameChoice.matching("陈", in: choices).map(\.name), ["陈伶", "小陈"])
        XCTAssertEqual(NameChoice.matching(" ", in: choices), choices)
        XCTAssertTrue(NameChoice.matching("王", in: choices).isEmpty)
    }

    func testReviewNamesShowDisplayNameButKeepKeys() async throws {
        func character(_ name: String, _ display: String) -> ReviewCharacter {
            ReviewCharacter(name: name, displayName: display, aliases: [], gender: .male, age: .adult, description: "",
                            existingId: nil, lineCount: 1, sampleSegmentId: nil)
        }
        let names = ReviewNames([character("师父〔12-3〕", "师父"), character("师父", "师父"), character("林冲", "林冲")])
        XCTAssertEqual(names("师父〔12-3〕"), "师父")
        XCTAssertEqual(names("旁白"), "旁白", "不在审核角色里的原样显示")
        XCTAssertEqual(ReviewNames.plain("男人〔5-0〕"), "男人", "正文里不显示内部编号")
        XCTAssertEqual(ReviewNames.plain("组合〔甲〕"), "组合〔甲〕", "不是内部编号的括号保留")
        XCTAssertEqual(names.merge(MergeSuggestion(from: "师父〔12-3〕", into: "师父")), "第 12 章第 4 批的“师父”并进同名角色“师父”",
                       "没有章节表时按内部章号显示，批次从 1 数")
        XCTAssertEqual(names.merge(MergeSuggestion(from: "师父〔12-3〕", into: "林冲")), "把“师父”并进“林冲”")

        // 真实审核数据：每个角色的显示名都来自 displayName，拒绝仍按内部键记
        let tmp = try TempDir("aw-review-names")
        defer { withExtendedLifetime(tmp) {} }
        let store = try await ProjectStore.open(url: try await tmp.createProject(CastingFlowTests.book))
        let casting = CastingStore(store: store)
        await casting.start(engine: ScriptedCastingLlm(), label: "测试", secondsPerBatch: 1)
        try await waitUntil("准备审核") { casting.phase == .review }
        let review = try XCTUnwrap(casting.review)
        for c in review.characters { XCTAssertEqual(casting.reviewNames(c.name), c.displayName) }
        if let first = review.characters.first(where: { $0.existingId == nil }) {
            casting.toggleReject(first.name)
            XCTAssertTrue(casting.rejected.contains(first.name))
        }
        await casting.shutdown()
    }
}

/// 模拟 M2 的“师父”场景：第 1 步按本批正文列出“师父”或“徒弟”；第 2 步把本批台词判给本批的局部称谓或“徒弟”。
private final class MasterTitleLlm: LlmEngine, @unchecked Sendable {
    func completeJson(request: LlmJsonRequest) async throws -> String {
        if request.schemaName.hasPrefix("dossier_") {
            return try await ScriptedCastingLlm(roles: []).completeJson(request: request)
        }
        let batch = request.user.components(separatedBy: "【本批】").dropFirst().joined()
        let master = batch.contains("师父第")
        let schema = (try? JSONSerialization.jsonObject(with: Data(request.schemaJson.utf8))) as? [String: Any]
        let props = schema?["properties"] as? [String: Any] ?? [:]
        if props["characters"] != nil {
            let item: [String: Any] = ["name": master ? "师父" : "徒弟", "aliases": [String](), "gender": "male",
                                       "age": "adult", "description": ""]
            return Self.json(["characters": [item]])
        }
        guard let lines = props["lines"] as? [String: Any] else { return #"{"changes":[]}"# }
        let count = lines["minItems"] as? Int ?? 0
        let itemProps = (lines["items"] as? [String: Any])?["properties"] as? [String: Any]
        let short = itemProps?["s"] != nil
        let names = (itemProps?[short ? "s" : "speaker"] as? [String: Any])?["enum"] as? [String] ?? []
        let pick = master ? (names.last { $0.hasPrefix("师父〔") } ?? "师父") : "徒弟"
        let out: [[String: Any]] = (0..<count).map { _ in
            [short ? "s" : "speaker": pick, short ? "e" : "emotion": "neutral", short ? "i" : "intensity": 0.5,
             short ? "c" : "confidence": 0.95]
        }
        return Self.json(["lines": out])
    }

    private static func json(_ value: Any) -> String {
        String(decoding: try! JSONSerialization.data(withJSONObject: value), as: UTF8.self)
    }
}
