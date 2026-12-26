// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 全书人物档案在界面层的流程：两步进度、任务期间修改、应用后写回、临时称呼合用（真 Rust 核心 + 假 LLM）。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class DossierFlowTests: XCTestCase {
    /// 台词超过一批，才会先认识全书人物。
    private static let book: String = {
        let lines = (0..<30).map { "林舟说：“第\($0)句。”\n苏晚说：“接第\($0)句。”" }.joined(separator: "\n")
        return "第一章 雨夜\n看见林舟，苏晚停下。\n\(lines)\n第二章 天亮\n林舟说：“天亮了。”\n苏晚说：“嗯。”\n"
    }()

    private var tmp: TempDir!
    private var store: ProjectStore!

    override func setUp() async throws {
        tmp = try TempDir("aw-dossier")
        store = try await ProjectStore.open(url: try await tmp.createProject(Self.book))
    }

    override func tearDown() async throws {
        store = nil
        tmp = nil
    }

    private func cast() async throws -> CastingStore {
        let casting = CastingStore(store: store)
        await casting.load()
        await casting.start(engine: ScriptedCastingLlm(), label: "假模型", secondsPerBatch: 1)
        try await waitUntil("选角跑完") { casting.phase == .review }
        try await waitUntil("档案读完") { casting.dossier.ready }
        return casting
    }

    private func person(_ casting: CastingStore, _ name: String) throws -> CastingPerson {
        try XCTUnwrap(casting.dossier.people.first { $0.name == name }, "\(casting.dossier.people.map(\.name))")
    }

    func testRenameDuringReviewIsShownAndWrittenOnApply() async throws {
        let casting = try await cast()
        XCTAssertNil(casting.dossier.step)
        let lin = try person(casting, "林舟")
        let taken = await casting.dossier.rename(lin.id, to: "苏晚")
        guard case .taken(_, "苏晚") = taken else { return XCTFail("\(taken)") }
        let renamed = await casting.dossier.rename(lin.id, to: "林先生")
        XCTAssertEqual(renamed, .renamed)
        XCTAssertTrue(casting.review?.characters.contains { $0.name == "林先生" } ?? false, "审核列表跟着换名字")
        let applied = await casting.apply(vault: VoiceVault(root: tmp.url.appendingPathComponent("声音库")))
        XCTAssertTrue(applied, casting.error ?? "")
        XCTAssertTrue(store.characters.contains { $0.name == "林先生" })
        XCTAssertFalse(store.characters.contains { $0.name == "林舟" })
        // 没有任务时改名立即写进工程
        _ = await casting.dossier.rename(try person(casting, "林先生").id, to: "林舟")
        XCTAssertTrue(store.characters.contains { $0.name == "林舟" })
    }

    func testRenameKeepsDecisionsAlreadyMadeInReview() async throws {
        let casting = try await cast()
        casting.toggleReject("林舟")
        XCTAssertEqual(casting.rejected, ["林舟"])
        _ = await casting.dossier.rename(try person(casting, "林舟").id, to: "林先生")
        XCTAssertEqual(casting.rejected, ["林先生"], "拒绝跟着人走，不因改名丢掉")
        let applied = await casting.apply(vault: VoiceVault(root: tmp.url.appendingPathComponent("声音库")))
        XCTAssertTrue(applied, casting.error ?? "")
        XCTAssertFalse(store.characters.contains { ["林舟", "林先生"].contains($0.name) })
    }

    func testMarkListsChaptersAndRebuildWaitsForTheJob() async throws {
        let casting = try await cast()
        await casting.dossier.mark(try person(casting, "苏晚"), notAPerson: true)
        XCTAssertEqual(casting.dossier.affected?.chapters, store.chapters.map(\.id))
        await casting.dossier.rebuild()
        XCTAssertNotNil(casting.dossier.error, "任务没结束不能重新整理")
        await casting.cancel()
        XCTAssertEqual(casting.phase, .idle)
        XCTAssertNil(casting.dossier.affected)
        XCTAssertTrue(try person(casting, "苏晚").excluded, "放弃选角也保留用户的标记")
        await casting.dossier.rebuild()
        XCTAssertNil(casting.dossier.error)
        XCTAssertFalse(casting.dossier.ready)
    }

    func testStepProgressIsSeparateFromLines() throws {
        let casting = CastingStore(store: store)
        casting.handle(.dossier(done: 0, total: 0, people: 0))
        XCTAssertNil(casting.dossier.remaining, "扫描时不知道要多久")
        casting.handle(.dossier(done: 0, total: 4, people: 0))
        XCTAssertEqual(casting.dossier.remaining, .seconds(DossierStore.secondsPerCall * 4))
        casting.handle(.dossier(done: 2, total: 4, people: 31))
        XCTAssertEqual(casting.dossier.step, .init(done: 2, total: 4, people: 31))
        XCTAssertEqual(casting.done, 0)
        casting.handle(.progress(doneBatches: 1, totalBatches: 9, recent: []))
        XCTAssertNil(casting.dossier.step)
        XCTAssertEqual(casting.total, 9)
    }

    func testTemporaryRolesMergeByTitleOnly() {
        func role(_ name: String, _ shown: String, _ lines: UInt32, existing: Int64? = nil) -> ReviewCharacter {
            ReviewCharacter(name: name, displayName: shown, aliases: [], gender: .unknown, age: .unknown, description: "",
                            existingId: existing, lineCount: lines, sampleSegmentId: nil)
        }
        let all = [role("少年〔1-0〕", "少年", 2), role("少年〔2-0〕", "少年", 5), role("掌柜〔2-0〕", "掌柜", 1), role("林舟", "林舟", 9)]
        XCTAssertEqual(all.filter(TemporaryRoles.isTemporary).count, 3)
        XCTAssertEqual(TemporaryRoles.merges(all), [MergeSuggestion(from: "少年〔1-0〕", into: "少年〔2-0〕")])
    }
}
