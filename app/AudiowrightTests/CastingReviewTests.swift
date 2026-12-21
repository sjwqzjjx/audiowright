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
        let applied = await casting.apply(localOnly: true)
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
        casting.acceptAll()
        XCTAssertTrue(casting.acceptedMerges.isEmpty)
        for merge in merges {
            casting.toggleMerge(merge)
            XCTAssertEqual(casting.acceptedMerges, [merge])
        }
        casting.toggleReject("张三")
        XCTAssertTrue(casting.acceptedMerges.isEmpty)
        await casting.cancel()
        XCTAssertEqual(casting.phase, .idle)
        withExtendedLifetime(tmp) {}
    }
}
