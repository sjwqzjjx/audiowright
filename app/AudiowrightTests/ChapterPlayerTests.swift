// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 章节播放器：离线手动渲染跑一章合成音频，核对高亮序列与总时长；时间线查找。

import AWCore
import AWInferenceProtocol
import CryptoKit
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
        await c.renderCurrentChapter()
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

    func testMixEditingReplacesQueuedAudioKeepsPauseAndRestoresLongBuffers() async throws {
        let store = try await renderedStore("第一章 调音\n" + String(repeating: "屋外下起了雨。\n", count: 14))
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let project = store.project
        let line = try project.chapterTimeline(chapterId: chapter)
        let first = try XCTUnwrap(line.entries.first).segmentId
        let output = try AudioOutput(offline: true)
        let log = HookLog()
        let player = ChapterPlayer(project: project, output: output, hooks: log.hooks, ticking: false)
        defer { player.shutdown() }
        await player.play(chapter: chapter)
        await player.settle()
        XCTAssertEqual(player.deliveredMs, 6_000)
        player.setMixEditing(true)
        await player.settle()
        XCTAssertEqual(player.deliveredMs, 250)
        try output.renderOffline(frames: 1_123)
        player.tick()
        player.pause()
        let paused = player.positionMs
        XCTAssertEqual(paused, 46)

        // 合成素材从章首开始，在人声前的停顿中检验实际换声和左右位置。
        let pcm = (0..<48_000).flatMap { i -> [Float] in
            let value = Float(0.1 * sin(Double(i) * 2 * .pi * 440 / 48_000))
            return [value, value]
        }
        let data = pcm.withUnsafeBytes { Data($0) }
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        let sounds = store.url.appendingPathComponent("sounds")
        try FileManager.default.createDirectory(at: sounds, withIntermediateDirectories: true)
        try data.write(to: sounds.appendingPathComponent(hash + ".f32"))
        var clip = MixSettings(fingerprint: hash, name: "测试音", kind: "music", frames: 48_000,
                               rangeMode: "chapter", offsetMs: -Int32(line.entries[0].startMs), durationMs: 5000,
                               gainDb: 0, pan: -1, fadeInMs: 0, fadeOutMs: 0, looping: true, loopStart: 0,
                               loopEnd: 0, crossfadeMs: 0, freeTail: false, muted: false, duckDb: 0,
                               attackMs: 80, releaseMs: 400, lookaheadMs: 80, holdMs: 180)
        func save(_ id: Int64?) throws -> Int64 {
            try project.saveMixClip(revision: project.editStatus().revision, id: id, first: first,
                                    last: first, settings: clip)
        }
        let id = try save(nil)
        await player.refreshMix()
        await player.settle()
        XCTAssertEqual(player.state, .paused)
        XCTAssertEqual(player.positionMs, paused)
        XCTAssertEqual(output.channels, 2)
        XCTAssertEqual(output.sampleRate, 48_000)
        player.resume()
        func checkSide(_ channel: Int) throws {
            try output.renderOffline(frames: 1_337)
            let planes = try XCTUnwrap(output.offlineBuffer?.floatChannelData)
            let peak = (0..<2).map { ch in (0..<1_337).map { abs(planes[ch][$0]) }.max() ?? 0 }
            XCTAssertGreaterThan(peak[channel], 0.01)
            XCTAssertLessThan(peak[1 - channel], 0.001)
            player.tick()
        }
        try checkSide(0)
        clip.pan = 1
        _ = try save(id)
        await player.refreshMix()
        try checkSide(1)
        XCTAssertEqual(player.positionMs, (2 * 1_123 + 2 * 1_337) / 48)
        try await measurePanEdits(player: player, output: output, frame: 2 * 1_123 + 2 * 1_337) { pan in
            clip.pan = pan
            _ = try save(id)
        }
        clip.muted = true
        _ = try save(id)
        await player.refreshMix()
        XCTAssertEqual(output.channels, 1)
        XCTAssertEqual(output.sampleRate, 24_000)
        player.setMixEditing(false)
        await player.settle()
        XCTAssertGreaterThan(player.deliveredMs, 2_000)
        XCTAssertTrue(log.hints.isEmpty)
        XCTAssertNil(player.error)
    }

    /// 每 5 ms 渲染真实输出。左右差消掉居中的人声，再与原始正弦相关，检查相位和声像。
    /// 计时含保存、重开计划和第一块变声输出，不含界面和物理设备延时。
    private func measurePanEdits(player: ChapterPlayer, output: AudioOutput, frame: Int,
                                 save: (Float) throws -> Void) async throws {
        var cursor = frame
        var silent = 0
        var times: [Double] = []
        var rendered = 0
        for i in 0..<40 {
            let pan: Float = i.isMultiple(of: 2) ? -1 : 1
            let start = ContinuousClock.now
            try save(pan)
            let refresh = Task { await player.refreshMix() }
            for _ in 0..<200 {
                try await Task.sleep(for: .milliseconds(5))
                try output.renderOffline(frames: 240)
                let planes = try XCTUnwrap(output.offlineBuffer?.floatChannelData)
                var correlation = 0.0
                var peak: Float = 0
                for j in 0..<240 {
                    peak = max(peak, abs(planes[0][j]), abs(planes[1][j]))
                    let reference = sin(Double(cursor + j) * 2 * .pi * 440 / 48_000)
                    correlation += Double(planes[1][j] - planes[0][j]) * reference
                }
                if peak < 0.0001 { silent += 1 }
                cursor += 240
                rendered += 240
                if rendered >= 1_600 {
                    rendered -= 1_600
                    player.tick()
                }
                if correlation * Double(pan) > 0.1 {
                    let elapsed = start.duration(to: .now).components
                    times.append(Double(elapsed.seconds) * 1_000 + Double(elapsed.attoseconds) / 1e15)
                    break
                }
            }
            await refresh.value
            guard times.count == i + 1 else { return XCTFail("第 \(i + 1) 次编辑后未检出预期相位和声像") }
        }
        XCTAssertEqual(silent, 0)
        print(String(format: "调音离线试听 40 次，P95 %.2f ms，静音块 %d", times.sorted()[37], silent))
    }

    func testMixRefreshCannotOverrideSeekOrRestartAfterStop() async throws {
        let store = try await renderedStore("第一章 测试\n甲走了。乙回来了。\n")
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let output = try AudioOutput(offline: true)
        let log = HookLog()
        let player = ChapterPlayer(project: store.project, output: output, hooks: log.hooks, ticking: false)
        defer { player.shutdown() }
        await player.play(chapter: chapter)
        await player.settle()
        player.setMixEditing(true)
        await player.seek(toMs: 1_345)
        await player.settle()
        XCTAssertEqual(player.positionMs, 1_345)
        XCTAssertEqual(player.deliveredMs, 250)
        player.setMixEditing(false)
        player.stop()
        await player.refreshMix()
        await player.settle()
        XCTAssertEqual(player.state, .stopped)
        XCTAssertFalse(output.isPlaying)
        XCTAssertEqual(player.positionMs, 0)
        XCTAssertNil(player.error)
    }

    /// 混音窗口固定在一章：听到章末停住，不跳到下一章；平时照常接着播下一章。
    func testMixEditingStopsAtChapterEndInsteadOfJumping() async throws {
        let store = try await renderedStore("第一章 开始\n天亮了。\n")
        let chapter = try XCTUnwrap(store.selectedChapterID)
        for editing in [true, false] {
            let output = try AudioOutput(offline: true)
            let log = HookLog()
            log.next = { [log] _ in log.changed.isEmpty ? chapter : nil }
            let player = ChapterPlayer(project: store.project, output: output, hooks: log.hooks, ticking: false)
            player.setMixEditing(editing)
            await player.play(chapter: chapter)
            var driver = OfflineDriver(player: player, output: output)
            try await driver.run { $0.state == .stopped || !log.changed.isEmpty }
            XCTAssertEqual(log.changed, editing ? [] : [chapter])
            player.shutdown()
        }
    }

    /// 缺一条素材：这条静音并提示，人声完整播完。
    func testMissingSoundIsMutedWithNoticeAndVoicePlaysThrough() async throws {
        let store = try await renderedStore("第一章 开始\n天亮了。\n屋外下起了雨。\n")
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let first = try XCTUnwrap(store.segments.first?.id)
        let file = try TestSound.add(to: store, at: first, name: "远处的雷声")
        try FileManager.default.removeItem(at: file)
        let output = try AudioOutput(offline: true)
        let player = ChapterPlayer(project: store.project, output: output, hooks: HookLog().hooks, ticking: false)
        defer { player.shutdown() }
        await player.play(chapter: chapter)
        let notice = try XCTUnwrap(player.error)
        XCTAssertTrue(notice.contains("远处的雷声"), notice)
        XCTAssertTrue(notice.contains("人声照常播放"), notice)
        var driver = OfflineDriver(player: player, output: output)
        try await driver.run { $0.state == .stopped }
        XCTAssertEqual(driver.highlights, store.segments.map(\.id))
    }

    /// 播放途中素材读不出：静音并提示，人声播完。
    func testSoundLostDuringPlaybackShowsNotice() async throws {
        let store = try await renderedStore("第一章 开始\n" + String(repeating: "屋外下起了雨。\n", count: 20))
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let first = try XCTUnwrap(store.segments.first?.id)
        let file = try TestSound.add(to: store, at: first, name: "远处的雷声")
        let output = try AudioOutput(offline: true)
        let player = ChapterPlayer(project: store.project, output: output, hooks: HookLog().hooks, ticking: false)
        defer { player.shutdown() }
        player.setMixEditing(true)
        await player.play(chapter: chapter)
        await player.settle()
        XCTAssertNil(player.error)
        // 原地截短：已打开的句柄也读不到原内容。
        let handle = try FileHandle(forWritingTo: file)
        try handle.truncate(atOffset: 8)
        try handle.close()
        var driver = OfflineDriver(player: player, output: output)
        try await driver.run { $0.state == .stopped }
        let notice = try XCTUnwrap(player.error)
        XCTAssertTrue(notice.contains("远处的雷声") && notice.contains("人声照常播放"), notice)
        XCTAssertEqual(driver.highlights, store.segments.map(\.id))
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
