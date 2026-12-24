// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class ReadbackControllerTests: XCTestCase {
    private func line(_ id: Int64, _ text: String, file: String = "old") -> ReadbackLine {
        ReadbackLine(id: id, index: UInt32(id - 1), spoken: text, language: "zh",
                     audio: URL(fileURLWithPath: "/tmp/\(file).wav"))
    }

    private func finish(_ review: ReadbackController) async throws {
        let end = ContinuousClock.now + .seconds(3)
        while review.running && ContinuousClock.now < end { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertFalse(review.running)
    }

    func testReviewPriorityAndKeepingOnlyOneVersion() async throws {
        let review = ReadbackController()
        let a = line(1, "重庆银行")
        let b = line(2, "请玉帝出场")
        let c = line(3, "第十二章")
        review.run([a, b, c], properNames: ["玉帝"]) {
            { line in
                switch line.id {
                case 1: return "重庆银行。"
                case 2: return "请玉弟出场"
                default: return "第12章"
                }
            }
        }
        try await finish(review)
        XCTAssertEqual(review.ordered([a, b, c]), [b, a, c])
        XCTAssertEqual(review.comparisons[b]?.issues.first?.properName, "玉帝")
        review.toggleKeep(b)
        XCTAssertEqual(review.ordered([a, b, c]), [a, b, c])
        XCTAssertNotNil(review.comparisons[b])
        let data = try JSONEncoder().encode(review.baseline([a, b, c]))
        let rows = try JSONDecoder().decode([ReadbackBaseline].self, from: data)
        XCTAssertEqual(rows.map(\.segmentID), [1, 2, 3])
        XCTAssertEqual(rows[1].audioFile, "old.wav")
        XCTAssertEqual(rows[1].comparison.transcript, "请玉弟出场")
        XCTAssertTrue(rows[1].kept)
        XCTAssertFalse(review.kept.contains(line(2, "请玉帝出场", file: "new")))
        XCTAssertFalse(review.kept.contains(line(2, "请玉帝登场")))
        review.toggleKeep(b)
        XCTAssertTrue(review.needsReview(b))
    }

    func testBadAudioDoesNotSkipOtherLines() async throws {
        let review = ReadbackController()
        let a = line(1, "损坏")
        let b = line(2, "下一句")
        review.run([a, b], properNames: []) {
            { line in
                if line == a { throw InferenceError(.invalidRequest, "音频已改变") }
                return line.spoken
            }
        }
        try await finish(review)
        XCTAssertEqual(review.failures[a], "音频已改变")
        XCTAssertEqual(review.comparisons[b]?.transcript, b.spoken)
        XCTAssertNil(review.error)
    }

    func testCancelledLateReplyCannotReplaceNewCheck() async throws {
        let review = ReadbackController()
        let a = line(1, "正确")
        let (started, start) = AsyncStream<Void>.makeStream()
        let (finished, finishOld) = AsyncStream<Void>.makeStream()
        review.run([a], properNames: []) {
            { _ in
                start.finish()
                try? await Task.sleep(for: .seconds(2))
                finishOld.finish()
                return "迟到"
            }
        }
        for await _ in started {}
        review.cancel()
        review.run([a], properNames: []) { { _ in "正确" } }
        for await _ in finished {}
        try await finish(review)
        XCTAssertEqual(review.comparisons[a]?.transcript, "正确")
        XCTAssertNil(review.error)
    }

    /// 回听期间按需暂停渲染：开始识别前暂停，完成、取消都恢复；连着重跑只暂停一次。
    func testRenderHoldWrapsRunAndCancel() async throws {
        let review = ReadbackController()
        var events: [String] = []
        let hold = ReadbackRenderHold(begin: { events.append("begin") }, end: { events.append("end") })
        let a = line(1, "一句")
        review.run([a], properNames: [], hold: hold) {
            { line in
                await MainActor.run { events.append("transcribe") }
                return line.spoken
            }
        }
        XCTAssertTrue(review.pausesRendering)
        try await finish(review)
        XCTAssertEqual(events, ["begin", "transcribe", "end"])
        XCTAssertFalse(review.pausesRendering)

        events = []
        let (started, start) = AsyncStream<Void>.makeStream()
        let slow: @Sendable () throws -> ReadbackController.Transcribe = {
            { _ in
                start.yield()
                try await Task.sleep(for: .seconds(5))
                return ""
            }
        }
        review.run([a], properNames: [], hold: hold, open: slow)
        var iterator = started.makeAsyncIterator()
        _ = await iterator.next()
        review.run([a], properNames: [], hold: hold, open: slow)
        _ = await iterator.next()
        XCTAssertEqual(events, ["begin"], "重跑不能先恢复再暂停")
        review.cancel()
        XCTAssertEqual(events, ["begin", "end"])
        review.cancel()
        XCTAssertEqual(events, ["begin", "end"], "重复取消不能重复恢复")
    }

    /// 前一轮还在等“暂停合成”时就重跑：新一轮也要等它完成才加载识别模型（8 GB 档的保护不能绕过）。
    func testRerunWaitsForUnfinishedBegin() async throws {
        let review = ReadbackController()
        let (gate, release) = AsyncStream<Void>.makeStream()
        let (begun, beginStarted) = AsyncStream<Void>.makeStream()
        var begins = 0
        let hold = ReadbackRenderHold(begin: {
            begins += 1
            beginStarted.yield()
            for await _ in gate {}
        }, end: {})
        let a = line(1, "一句")
        let open: @Sendable () throws -> ReadbackController.Transcribe = { { line in line.spoken } }
        review.run([a], properNames: [], hold: hold, open: open)
        var iterator = begun.makeAsyncIterator()
        _ = await iterator.next()
        review.run([a], properNames: [], hold: hold, open: open)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertNil(review.comparisons[a], "暂停合成还没完成就开始识别了")
        release.finish()
        try await finish(review)
        XCTAssertEqual(review.comparisons[a]?.transcript, a.spoken)
        XCTAssertEqual(begins, 1)
    }

    /// 回听列表按打开时快照的 ID 从库里读：句子状态随渲染事件改变时加载键不变，列表仍读到最新音频。
    func testLinesComeFromSnapshotIDsAndSourceIgnoresStatus() async throws {
        let tmp = try TempDir("aw-readback-ids")
        defer { withExtendedLifetime(tmp) {} }
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 4)))
        let c = RenderController(store: store, engine: FakeEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let ids = store.segments.filter { $0.kind != .heading }.map(\.id)
        let source = ReadbackSource(project: ObjectIdentifier(store.project), segmentIDs: ids,
                                    refresh: UUID(), properNames: [])
        XCTAssertTrue(try ReadbackController.lines(project: store.project, ids: ids).isEmpty, "还没合成不能回听")
        await c.start()
        await c.renderCurrentChapter()
        try await waitUntil("合成完") { store.segments.allSatisfy { $0.status == .ready } }
        await c.shutdown()
        let again = ReadbackSource(project: ObjectIdentifier(store.project), segmentIDs: ids,
                                   refresh: source.refresh, properNames: [])
        XCTAssertEqual(source, again, "句子状态变化不能改变回听的加载键")
        let lines = try ReadbackController.lines(project: store.project, ids: ids + [999_999])
        XCTAssertEqual(lines.map(\.id), ids, "已删除的句子应跳过")
    }

    /// check() 的核对：朗读稿或音频改了的句子记为失败，其余句子照常识别。
    func testValidateFailureMarksChangedLineOnly() async throws {
        let tmp = try TempDir("aw-readback-validate")
        defer { withExtendedLifetime(tmp) {} }
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 3)))
        let c = RenderController(store: store, engine: FakeEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        await c.start()
        await c.renderCurrentChapter()
        try await waitUntil("合成完") { store.segments.allSatisfy { $0.status == .ready } }
        await c.shutdown()
        let project = store.project
        let lines = try ReadbackController.lines(project: project, ids: store.segments.map(\.id))
        XCTAssertGreaterThanOrEqual(lines.count, 2)
        let changed = lines[0], kept = lines[1]
        XCTAssertNoThrow(try ReadbackController.validate(changed, project: project))
        try project.setSpokenText(id: changed.id, text: "改过的读法")
        XCTAssertThrowsError(try ReadbackController.validate(changed, project: project)) { error in
            XCTAssertEqual((error as? InferenceError)?.kind, .invalidRequest)
        }
        let review = ReadbackController()
        review.run([changed, kept], properNames: []) {
            { line in
                try ReadbackController.validate(line, project: project)
                return line.spoken
            }
        }
        try await finish(review)
        XCTAssertEqual(review.failures[changed], ReadbackController.staleMessage)
        XCTAssertNil(review.comparisons[changed])
        XCTAssertEqual(review.comparisons[kept]?.transcript, kept.spoken)
        XCTAssertNil(review.error)
    }
}
