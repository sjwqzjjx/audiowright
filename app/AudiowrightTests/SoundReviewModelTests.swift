// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class SoundReviewModelTests: XCTestCase {
    private func setup() async throws -> (TempDir, Project, URL, SoundAnalysis) {
        let tmp = try TempDir("aw-sound-review")
        let root = try await tmp.createProject("第一章 初见\n甲敲门。\n玻璃碎了。\n")
        let project = try Project.open(path: root.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        return (tmp, project, root, SoundAnalysis(chapterID: chapter.id, title: chapter.title, scope: .chapter, selected: nil,
                                                  revision: try project.editStatus().revision, estimatedSeconds: 10))
    }

    /// 记录没读完就分析，会用空历史覆盖用户以前的决定。
    func testNothingChangesBeforeHistoryIsLoaded() async throws {
        let (tmp, project, root, plan) = try await setup()
        defer { withExtendedLifetime(tmp) {} }
        let first = SoundReviewModel(project: project, url: root, chapter: plan.chapterID)
        await first.load()
        await first.analyze(plan)
        var item = try XCTUnwrap(first.review.items.first, first.failure ?? "")
        item.state = .rejected
        item.reason = "与台词重复"
        await first.update(item, action: .save, insert: { _, _, _ in nil }, generate: { _, _, _ in })

        let second = SoundReviewModel(project: project, url: root, chapter: plan.chapterID)
        XCTAssertFalse(second.canChange)
        second.active = true
        await second.analyze(plan)
        let saved = try await SoundLibrary.shared.review(projectURL: root, chapterID: plan.chapterID)
        XCTAssertEqual(saved.items.first?.state, .rejected, "旧决定被覆盖")
        await second.load()
        XCTAssertTrue(second.canChange)
        await second.analyze(plan)
        XCTAssertEqual(second.review.items.first?.reason, "与台词重复")
    }

    func testUnreadableHistoryStaysLockedUntilReload() async throws {
        let (tmp, project, root, plan) = try await setup()
        defer { withExtendedLifetime(tmp) {} }
        let file = try SoundFiles.folder(root).appendingPathComponent("review-\(plan.chapterID).json")
        try Data("坏".utf8).write(to: file)
        let model = SoundReviewModel(project: project, url: root, chapter: plan.chapterID)
        await model.load()
        XCTAssertNotNil(model.failure)
        XCTAssertFalse(model.canChange)
        await model.analyze(plan)
        XCTAssertEqual(try Data(contentsOf: file), Data("坏".utf8), "读不出来的记录不能覆盖")
        try FileManager.default.removeItem(at: file)
        await model.load()
        XCTAssertTrue(model.canChange)
    }

    func testFailedInsertIsNotRecordedAndSuccessIsRecordedOnce() async throws {
        let (tmp, project, root, plan) = try await setup()
        defer { withExtendedLifetime(tmp) {} }
        let assets = try await SoundLibrary.shared.load(projectURL: root)
        let knock = try XCTUnwrap(assets.first { $0.matches("敲门") })
        let model = SoundReviewModel(project: project, url: root, chapter: plan.chapterID)
        await model.load()
        await model.analyze(plan)
        var item = try XCTUnwrap(model.review.items.first { $0.event == "敲门" })
        item.state = .accepted
        await model.update(item, action: .insert(.local(knock)), insert: { _, _, _ in nil }, generate: { _, _, _ in })
        XCTAssertNil(model.review.items.first { $0.id == item.id }?.trackID)
        var calls = 0
        for _ in 0..<2 {
            let current = try XCTUnwrap(model.review.items.first { $0.id == item.id })
            await model.update(current, action: .insert(.local(knock)), insert: { _, _, _ in calls += 1; return 9 }, generate: { _, _, _ in })
        }
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(model.review.items.first { $0.id == item.id }?.trackID, 9)
    }

    /// 下载内置素材期间关掉面板：不再插入，也不能用旧记录盖掉重新打开后做的决定。
    func testClosingWhileDownloadingNeitherInsertsNorOverwritesNewerReview() async throws {
        let (tmp, project, root, plan) = try await setup()
        defer { withExtendedLifetime(tmp) {} }
        let assets = try await SoundLibrary.shared.load(projectURL: root)
        let knock = try XCTUnwrap(assets.first { $0.matches("敲门") })
        let sound = BuiltinSound(id: "sfx-test", kind: "sfx", group: "", name: "测试", tags: ["敲门"], frames: 1, channels: 1,
                                 bytes: 1, sha256: "", fingerprint: String(repeating: "a", count: 64), model: "")
        let (gate, open) = AsyncStream.makeStream(of: Void.self)
        let old = SoundReviewModel(project: project, url: root, chapter: plan.chapterID, obtain: { _, _ in
            for await _ in gate {}
            return knock
        })
        await old.load()
        await old.analyze(plan)
        var item = try XCTUnwrap(old.review.items.first { $0.event == "敲门" })
        item.state = .accepted
        var calls = 0
        let accepted = item
        let work = Task {
            await old.update(accepted, action: .insert(.builtin(sound)), insert: { _, _, _ in calls += 1; return 9 },
                             generate: { _, _, _ in })
        }
        while old.fetching == nil { await Task.yield() }
        XCTAssertEqual(old.fetching, item.id)
        XCTAssertFalse(old.canChange)
        old.active = false

        let new = SoundReviewModel(project: project, url: root, chapter: plan.chapterID)
        await new.load()
        item.state = .rejected
        item.reason = "不要"
        await new.update(item, action: .save, insert: { _, _, _ in nil }, generate: { _, _, _ in })
        open.finish()
        await work.value
        XCTAssertEqual(calls, 0)
        XCTAssertNil(old.fetching)
        let saved = try await SoundLibrary.shared.review(projectURL: root, chapterID: plan.chapterID)
        XCTAssertEqual(saved.items.first { $0.id == item.id }?.state, .rejected)
    }
}
