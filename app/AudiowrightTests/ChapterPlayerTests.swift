// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 章节播放器：离线手动渲染跑一章合成音频，核对高亮序列与总时长；时间线查找。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class ChapterPlayerTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-player") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    /// 建书并用音调引擎渲完当前章。
    private func renderedStore(_ text: String) async throws -> ProjectStore {
        let store = try await ProjectStore.open(url: try await tmp.createProject(text))
        let c = RenderController(store: store, engine: ToneEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        _ = await c.start()
        let chapter = try XCTUnwrap(store.selectedChapterID)
        try await waitUntil("本章合成完", timeout: 30) { store.chapterStatus[chapter].map { $0.ready == $0.total } ?? false }
        return store
    }

    func testOfflineChapterHighlightsEveryEntryInOrder() async throws {
        let store = try await renderedStore("第一章 开始\n甲走进屋子。\n乙说：“你来了。”\n丙一直没有说话，只是看着窗外。\n")
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let project = store.project
        let timeline = try await Task.detached { try project.chapterTimeline(chapterId: chapter) }.value
        XCTAssertTrue(timeline.complete)
        let output = try AudioOutput(offline: true)
        let log = HookLog()
        let player = ChapterPlayer(project: project, output: output, hooks: log.hooks, ticking: false)
        await player.play(chapter: chapter)
        var driver = OfflineDriver(player: player, output: output)
        try await driver.run { $0.state == .stopped }

        XCTAssertEqual(driver.highlights, timeline.entries.map(\.segmentId), "高亮序列与时间线一致")
        XCTAssertEqual(player.deliveredMs, timeline.durationMs, "拉到的音频总长 = 时间线时长")
        XCTAssertEqual(player.durationMs, timeline.durationMs)
        XCTAssertNil(player.error)
        XCTAssertTrue(log.hints.isEmpty, "全部就绪时不需要提示渲染器")
    }

    func testTimelineLookup() {
        let t = PlaybackTimeline(ChapterTimeline(entries: [
            TimelineEntry(segmentId: 10, startMs: 1_500, endMs: 2_000),
            TimelineEntry(segmentId: 11, startMs: 2_400, endMs: 3_000),
            TimelineEntry(segmentId: 12, startMs: 3_000, endMs: 3_500),
        ], complete: true, durationMs: 5_000, skipped: [], firstUnreadyId: nil))
        XCTAssertNil(t.segment(at: 0), "第一句之前")
        XCTAssertEqual(t.segment(at: 1_500), 10)
        XCTAssertEqual(t.segment(at: 2_200), 10, "句间停顿保持上一句")
        XCTAssertEqual(t.segment(at: 3_000), 12)
        XCTAssertEqual(t.segment(at: 4_900), 12)
        XCTAssertEqual(t.start(of: 11), 2_400)
        XCTAssertNil(t.start(of: 99))
        XCTAssertEqual(t.neighbor(of: 11, offset: 1), 12)
        XCTAssertEqual(t.neighbor(of: 11, offset: -1), 10)
        XCTAssertNil(t.neighbor(of: 12, offset: 1))
        XCTAssertNil(t.neighbor(of: 10, offset: -1))
        XCTAssertEqual(t.durationMs, 5_000)
        XCTAssertTrue(t.complete)
    }
}
