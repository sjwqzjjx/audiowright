// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 播放器流程：等待渲染时缓冲并提示、点句播放、上下句、跳转丢弃旧块、章末进下一个朗读章、倍速。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class ChapterPlayerFlowTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-player-flow") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private static let chapterText = "第一章 开始\n甲走进屋子。\n乙说：“你来了。”\n丙一直没有说话。\n丁把门关上了。\n"

    private func open(_ text: String, engine: ToneEngine) async throws -> (ProjectStore, RenderController) {
        let store = try await ProjectStore.open(url: try await tmp.createProject(text))
        let c = RenderController(store: store, engine: engine,
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        _ = await c.start()
        return (store, c)
    }

    private func waitChapter(_ store: ProjectStore, _ id: Int64, ready: (RenderStatus) -> Bool) async throws {
        try await waitUntil("章进度", timeout: 30) { store.chapterStatus[id].map(ready) ?? false }
    }

    private func timeline(_ store: ProjectStore, _ chapter: Int64) async throws -> ChapterTimeline {
        let project = store.project
        return try await Task.detached { try project.chapterTimeline(chapterId: chapter) }.value
    }

    private func makePlayer(_ store: ProjectStore, _ log: HookLog) throws -> (ChapterPlayer, OfflineDriver) {
        let output = try AudioOutput(offline: true)
        let player = ChapterPlayer(project: store.project, output: output, hooks: log.hooks, ticking: false)
        return (player, OfflineDriver(player: player, output: output))
    }

    func testWaitingForRenderBuffersHintsAndResumes() async throws {
        let engine = ToneEngine()
        engine.gate(after: 2)  // 标题和第一句放行，后面的等
        let (store, _) = try await open(Self.chapterText, engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready >= 2 }
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        try await driver.run { $0.state == .buffering && !log.hints.isEmpty && $0.waitingFor != nil }
        let waiting = try XCTUnwrap(player.waitingFor)
        XCTAssertEqual(log.hints.first, waiting)
        XCTAssertEqual(store.segments.firstIndex { $0.id == waiting }, 2, "等的是第二句正文")

        engine.release()
        try await driver.run { $0.state == .stopped }
        let full = try await timeline(store, chapter)
        XCTAssertTrue(full.complete)
        XCTAssertEqual(driver.highlights, full.entries.map(\.segmentId), "补上后接着播，高亮不跳错")
        XCTAssertNil(player.error)
    }

    func testPlaySegmentStartsAtItsTimelineStart() async throws {
        let (store, _) = try await open(Self.chapterText, engine: ToneEngine())
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        let line = try await timeline(store, chapter)
        let target = line.entries[3]
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(segment: target.segmentId, chapter: chapter)
        XCTAssertEqual(player.currentSegmentID, target.segmentId)
        XCTAssertEqual(player.positionMs, target.startMs)
        try await driver.advance(3)
        XCTAssertEqual(driver.highlights.first, target.segmentId)
        XCTAssertGreaterThanOrEqual(player.positionMs, target.startMs)
    }

    func testStepMovesToNeighbor() async throws {
        let (store, _) = try await open(Self.chapterText, engine: ToneEngine())
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        let ids = try await timeline(store, chapter).entries.map(\.segmentId)
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        try await driver.run { $0.currentSegmentID == ids[0] }
        await player.step(1)
        XCTAssertEqual(player.currentSegmentID, ids[1])
        await player.step(1)
        XCTAssertEqual(player.currentSegmentID, ids[2])
        await player.step(-1)
        XCTAssertEqual(player.currentSegmentID, ids[1])
        player.pause()
        await player.step(1)
        XCTAssertEqual(player.state, .paused, "暂停时跳句保持暂停")
        XCTAssertEqual(player.currentSegmentID, ids[2])
    }

    func testStaleFetchAfterSeekIsDropped() async throws {
        let (store, _) = try await open(Self.chapterText, engine: ToneEngine())
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        let line = try await timeline(store, chapter)
        let last = try XCTUnwrap(line.entries.last)
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        await player.play(segment: last.segmentId, chapter: chapter)
        try await driver.advance(3)
        XCTAssertEqual(driver.highlights, [last.segmentId])
        XCTAssertGreaterThanOrEqual(player.positionMs, last.startMs)
    }

    func testAdvancesOnlyToNarratedChapter() async throws {
        let (store, c) = try await open(TestBooks.big(chapters: 3, sentences: 2), engine: ToneEngine())
        let ids = store.chapters.map(\.id)
        try store.project.setChapterNarrate(chapterId: ids[1], narrate: false)
        await c.enqueueBook()
        try await waitChapter(store, ids[0]) { $0.ready == $0.total }
        await store.refreshAllStatuses()
        try await waitUntil("第三章合成完", timeout: 30) {
            Task { await store.refreshAllStatuses() }
            return store.chapterStatus[ids[2]].map { $0.ready == $0.total && $0.total > 0 } ?? false
        }
        let chapters = try store.project.chapters()
        XCTAssertNil(ChapterPlayer.nextNarrated(after: ids[2], in: chapters))
        XCTAssertEqual(ChapterPlayer.nextNarrated(after: ids[0], in: chapters), ids[2])
        let log = HookLog()
        log.next = { ChapterPlayer.nextNarrated(after: $0, in: chapters) }
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: ids[0])
        try await driver.run { $0.chapterID == ids[2] && $0.currentSegmentID != nil }
        XCTAssertEqual(log.changed, [ids[2]])
        try await driver.run { $0.state == .stopped }
        XCTAssertEqual(log.changed, [ids[2]], "最后一章播完就停")
    }

    /// 音频设备切换（拔耳机等）后引擎会停：播放器从原位置重开，保持播放。
    func testRouteChangeReopensAtPosition() async throws {
        let (store, _) = try await open(Self.chapterText, engine: ToneEngine())
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        let ids = try await timeline(store, chapter).entries.map(\.segmentId)
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        try await driver.run { $0.currentSegmentID == ids[2] }
        let before = player.positionMs
        await player.routeChanged()
        XCTAssertEqual(player.positionMs, before, "从原位置重开")
        XCTAssertEqual(player.currentSegmentID, ids[2])
        try await driver.run { $0.state == .stopped }
        XCTAssertEqual(driver.highlights, ids, "重开后接着播完")
    }

    func testRateMenuValues() async throws {
        let (store, _) = try await open(Self.chapterText, engine: ToneEngine())
        let log = HookLog()
        let (player, _) = try makePlayer(store, log)
        player.setRate(1.5)
        XCTAssertEqual(player.rate, 1.5)
        XCTAssertEqual(player.output.rate, 1.5)
        player.setRate(3)
        XCTAssertEqual(player.rate, 2)
        player.setRate(1.2)
        XCTAssertEqual(player.rate, 1.25)
    }

    /// seg4b I1：A 章播完自动进只合成了一部分的 B 章，总时长要换成 B 的（不沿用 A 的）。
    func testDurationResetsWhenAdvancingToPartialChapter() async throws {
        let engine = ToneEngine()
        let (store, c) = try await open(TestBooks.big(chapters: 2, sentences: 6), engine: engine)
        let ids = store.chapters.map(\.id)
        try await waitChapter(store, ids[0]) { $0.ready == $0.total }
        // B 章只放行标题和第一句
        engine.gate(after: engine.servedCount + 2)
        await c.enqueueChapter(ids[1])
        try await waitUntil("B 章合成两句", timeout: 30) {
            Task { await store.refreshAllStatuses() }
            return (store.chapterStatus[ids[1]]?.ready ?? 0) >= 2
        }
        let a = try await timeline(store, ids[0])
        let b = try await timeline(store, ids[1])
        XCTAssertFalse(b.complete)
        XCTAssertLessThan(b.durationMs, a.durationMs)
        let log = HookLog()
        log.next = { $0 == ids[0] ? ids[1] : nil }
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: ids[0])
        try await driver.run { $0.chapterID == ids[1] && $0.currentSegmentID != nil }
        XCTAssertEqual(player.durationMs, b.durationMs, "进 B 章后总时长沿用了 A 章")
        XCTAssertFalse(player.durationKnown)
        // 拖到不完整时间线以外：起点限制在已就绪前缀内
        await player.seek(toMs: a.durationMs)
        XCTAssertLessThanOrEqual(player.positionMs, b.durationMs)
        engine.release()
    }

    /// seg4b I2：边听边“换一版”前面的句子（时长变了），流按新计划给块，播放器的时间线也要跟着刷新。
    func testTimelineRefreshesAfterEarlierSegmentRegenerated() async throws {
        let engine = ToneEngine()
        engine.gate(after: 3)  // 标题 + 前两句
        let (store, c) = try await open(Self.chapterText, engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready >= 3 }
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        try await driver.advance(2)
        // 后面的句子补齐：播放器的时间线变完整，流还停在旧前缀的计划上
        engine.release()
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        try await driver.run { $0.durationKnown }
        let first = try XCTUnwrap(store.segments.first { $0.kind != .heading })
        let served = engine.servedCount
        engine.setExtra(seconds: 0.8)
        await c.regenerate(first.id)
        try await waitUntil("换一版完成", timeout: 30) {
            engine.servedCount > served && store.segment(first.id)?.status == .ready
        }
        try await Task.sleep(for: .milliseconds(100))
        try await driver.run { $0.state == .stopped }
        let fresh = PlaybackTimeline(try await timeline(store, chapter))
        XCTAssertEqual(player.timeline, fresh, "播放器还拿着换一版之前的时间线")
        XCTAssertNil(player.error)
    }

    /// 短章已完整预取，播放中的旧块仍然有效，结束后的时间线要反映新时长。
    func testEndRefreshesFullyPrefetchedChapterAfterRegeneration() async throws {
        let engine = ToneEngine()
        let (store, controller) = try await open("第一章 开始\n风停了。\n", engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready == $0.total }
        let (player, base) = try makePlayer(store, HookLog())
        var driver = base
        await player.play(chapter: chapter)
        await player.settle()
        let old = try XCTUnwrap(player.timeline)
        XCTAssertTrue(old.complete)
        XCTAssertEqual(player.deliveredMs, old.durationMs)
        let id = try XCTUnwrap(old.entries.last?.segmentId)
        engine.setExtra(seconds: 0.8)
        await controller.regenerate(id)
        try await waitUntil("新版本时长写入") {
            guard let line = try? store.project.chapterTimeline(chapterId: chapter) else { return false }
            return line.complete && line.durationMs > old.durationMs
        }
        try await driver.run { $0.state == .stopped }
        let fresh = PlaybackTimeline(try await timeline(store, chapter))
        XCTAssertGreaterThan(fresh.durationMs, old.durationMs)
        XCTAssertEqual(player.durationMs, fresh.durationMs)
        XCTAssertEqual(player.timeline, fresh)
        XCTAssertNil(player.currentSegmentID)
    }

    /// seg4b I4：播放遇到合成失败的句子自动跳过（正常停顿），提示“第 N 句合成失败，已跳过”，后面照常播。
    func testFailedSegmentIsSkippedWithNotice() async throws {
        let engine = ToneEngine()
        engine.setFailMarker("乙说")
        let (store, c) = try await open(Self.chapterText, engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready + $0.failed == $0.total && $0.failed == 1 }
        let bad = try XCTUnwrap(store.segments.first { $0.textRaw.contains("乙说") })
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(chapter: chapter)
        try await driver.run { $0.skipNotice != nil }
        XCTAssertEqual(player.skipNotice?.segmentId, bad.id)
        XCTAssertEqual(player.skipNotice?.segmentIndex, bad.idx + 1)
        XCTAssertEqual(ChapterPlayer.skipText(try XCTUnwrap(player.skipNotice)), "第 \(bad.idx + 1) 句合成失败，已跳过")
        try await driver.run { $0.state == .stopped }
        let expected = store.segments.filter { $0.id != bad.id && $0.kind != .pause }.map(\.id)
        XCTAssertEqual(driver.highlights, expected, "跳过失败句后后面的句子照常高亮")
        XCTAssertFalse(log.hints.contains(bad.id), "不该去等失败句")
        XCTAssertNil(player.error)

        // 重试成功后它回到时间线里
        engine.setFailMarker(nil)
        await c.regenerate(bad.id)
        try await waitUntil("重试成功", timeout: 30) { store.segment(bad.id)?.status == .ready }
        await player.play(chapter: chapter)
        XCTAssertTrue(player.timeline?.contains(bad.id) ?? false)
        XCTAssertTrue(player.timeline?.skipped.isEmpty ?? false)
    }

    /// seg4b I5：点还没合成的句子：位置定到这句、只提示渲染器做这句（不被合成前沿覆盖），
    /// 显示“正在合成这一句…”，就绪后从这句开始播。
    func testPlayUnrenderedSegmentWaitsForItThenStartsThere() async throws {
        let engine = ToneEngine()
        engine.gate(after: 2)  // 只有标题和第一句
        let (store, _) = try await open(Self.chapterText, engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready >= 2 }
        let target = try XCTUnwrap(store.segments.last)
        let log = HookLog()
        let (player, base) = try makePlayer(store, log)
        var driver = base
        await player.play(segment: target.id, chapter: chapter)
        XCTAssertEqual(player.pendingTarget, target.id)
        XCTAssertEqual(player.currentSegmentID, target.id, "位置定到点的那一句")
        XCTAssertEqual(player.state, .buffering)
        try await driver.advance(10)
        XCTAssertEqual(log.hints, [target.id], "提示被合成前沿覆盖了")
        XCTAssertEqual(ChapterPlayer.pendingText, "正在合成这一句…")

        engine.release()
        try await driver.run { $0.state == .playing && $0.pendingTarget == nil }
        let line = try await timeline(store, chapter)
        let start = try XCTUnwrap(line.entries.first { $0.segmentId == target.id }?.startMs)
        XCTAssertGreaterThanOrEqual(player.positionMs, start, "从点的那一句开始播")
        XCTAssertEqual(player.currentSegmentID, target.id)
        XCTAssertEqual(driver.highlights, [target.id])
    }

    /// 等某句合成时用户换了位置：不再等它。
    func testSeekCancelsPendingTarget() async throws {
        let engine = ToneEngine()
        engine.gate(after: 2)
        let (store, _) = try await open(Self.chapterText, engine: engine)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitChapter(store, chapter) { $0.ready >= 2 }
        let target = try XCTUnwrap(store.segments.last)
        let log = HookLog()
        let (player, _) = try makePlayer(store, log)
        await player.play(segment: target.id, chapter: chapter)
        XCTAssertEqual(player.pendingTarget, target.id)
        await player.play(chapter: chapter, fromMs: 0)
        XCTAssertNil(player.pendingTarget)
        engine.release()
    }
}
