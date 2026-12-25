// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 角色库改名：全书生效、不重做成品；重名时合并到已有角色，可撤销。

import AWCore
import SwiftUI
import XCTest
@testable import Audiowright

@MainActor
final class RenameCharacterTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?

    override func setUp() async throws {
        tmp = try TempDir("aw-rename")
        suiteName = "aw-rename-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    /// 两章都有“陈令”的台词，第一章已合成完；另有一个“陈伶”，声音不同。
    private func open(_ engine: FakeEngine) async throws -> (AppModel, ProjectStore, wrong: Int64, right: Int64) {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        model = m
        let url = try await tmp.createProject("第1章 甲\n　　陈令说：“你好。”\n　　夜深了。\n第2章 乙\n　　陈令说：“走吧。”\n")
        let ids: (Int64, Int64) = try await Task.detached {
            let p = try Project.open(path: url.path)
            let wrong = try p.addCharacter(name: "陈令", gender: .male, age: .young)
            let right = try p.addCharacter(name: "陈伶", gender: .male, age: .young)
            for chapter in try p.chapters() {
                for s in try p.segments(chapterId: chapter.id, offset: 0, limit: 100) where s.kind == .dialogue {
                    _ = try p.setSegmentSpeaker(segmentId: s.id, characterId: wrong)
                }
            }
            _ = try p.setCharacterVoice(characterId: right, voiceId: "qwen3:ryan")
            _ = try p.setNarrationMode(mode: .multi)
            return (wrong, right)
        }.value
        await m.open(url: url)
        let store = try XCTUnwrap(m.project, m.banner ?? "")
        await m.renderer?.renderCurrentChapter()
        try await waitUntil("第一章合成完") { store.segments.allSatisfy { $0.status == .ready } }
        return (m, store, ids.0, ids.1)
    }

    func testRenameAppliesToWholeBookAndKeepsAudio() async throws {
        let engine = FakeEngine()
        let (m, store, wrong, _) = try await open(engine)
        let calls = engine.callCount
        let problem = await m.renameCharacter(wrong, to: "陈玲")
        XCTAssertNil(problem)
        XCTAssertEqual(store.character(wrong)?.name, "陈玲")
        XCTAssertEqual(store.character(wrong)?.lineCount, 2)
        XCTAssertTrue(store.segments.allSatisfy { $0.status == .ready })
        XCTAssertEqual(engine.callCount, calls, "改名不该重新合成")
        let refused = await m.renameCharacter(wrong, to: "旁白")
        guard case .refused = refused else { return XCTFail("保留名没有拒绝") }

        let revision = try store.project.editStatus().revision
        let undone = await m.renderer?.replayEdit(revision: revision, redo: false)
        XCTAssertEqual(undone, true)
        XCTAssertEqual(store.character(wrong)?.name, "陈令")
    }

    func testTakenNameOffersMergeAcrossTheBook() async throws {
        let engine = FakeEngine()
        let (m, store, wrong, right) = try await open(engine)
        let problem = await m.renameCharacter(wrong, to: "陈伶")
        XCTAssertEqual(problem, .taken(id: right, name: "陈伶"))
        XCTAssertEqual(store.character(wrong)?.name, "陈令", "没确认合并前不能动")

        await m.previewSwitch(.merge(from: wrong, into: right))
        let pending = try XCTUnwrap(m.pendingVoiceSwitch, m.voiceFailure ?? "没有请用户确认")
        XCTAssertEqual(pending.plan.segmentIds.count, 2, "两章的台词都要换")
        XCTAssertTrue(pending.summary.hasPrefix("“陈令”的全部台词归到“陈伶”"), pending.summary)
        m.pendingVoiceSwitch = nil
        try await m.commitSwitch(pending)
        XCTAssertNil(store.character(wrong))
        XCTAssertEqual(store.character(right)?.lineCount, 2)
        XCTAssertEqual(store.segments.first { $0.kind == .dialogue }?.characterId, right)
        try await waitUntil("合成过的那章用新声音重做") {
            engine.requests.last?.voiceId == "qwen3:ryan" && store.segments.allSatisfy { $0.status == .ready }
        }
    }
}
