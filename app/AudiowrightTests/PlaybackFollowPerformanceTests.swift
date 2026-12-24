// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import AWCore
import SwiftUI
import XCTest
@testable import Audiowright

/// 在真实窗口里试听一千多句的长章：每切到下一句，界面都不能卡住主线程。
@MainActor
final class PlaybackFollowPerformanceTests: XCTestCase {
    private static let sentences = 1_500

    private static var book: String {
        "第一章 长章\n" + (1...sentences).map { i in
            switch i % 3 {
            case 0: "甲说：“这是第\(i)句，你听见了吗？”"
            case 1: "第\(i)句旁白。"
            default: "第\(i)句旁白写得长一些，好让它在窗口里折成两行：" + String(repeating: "雨一直下，街上没有人，", count: 5) + "天黑了。"
            }
        }.joined(separator: "\n") + "\n"
    }

    func testFollowingLongChapterStaysSmooth() async throws {
        let tmp = try TempDir("aw-follow-perf")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(Self.book)
        let settings = AppSettings(defaults: .standard, persist: false)
        let model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                             client: nil, configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { ToneEngine() })
        await model.open(url: url)
        let store = try XCTUnwrap(model.project)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        await model.renderer?.enqueueChapter(chapter)
        model.renderer?.resume()
        try await waitUntil("整章合成", timeout: 90) { store.chapterStatus[chapter].map { $0.ready == $0.total } ?? false }

        let output = try AudioOutput(offline: true)
        model.player?.shutdown()
        let player = ChapterPlayer(project: store.project, output: output, hooks: HookLog().hooks, ticking: false)
        model.player = player
        let window = NSWindow(contentRect: NSRect(x: 60, y: 60, width: 1_440, height: 900), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: RootView().environment(model))
        window.orderFrontRegardless()
        defer { window.close() }

        let ids = try await Task.detached { [project = store.project] in
            try project.chapterTimeline(chapterId: chapter).entries.map(\.segmentId)
        }.value
        for start in [5, ids.count / 2, ids.count - 60] {
            let clock = ContinuousClock.now
            await player.play(segment: ids[start], chapter: chapter)
            let opened = ContinuousClock.now - clock
            _ = await store.ensureLoaded(ids[start])
            try await Task.sleep(for: .milliseconds(800))
            let follow = try await run(player, output, ticks: 120)
            let stepClock = ContinuousClock.now
            for _ in 0..<5 { await player.step(1) }
            let step = (ContinuousClock.now - stepClock) / 5
            print("AWPERF 第 \(start) 句起：打开 \(opened)，切句 \(follow.changes) 次，最长卡顿 \(follow.worst)，主线程占用 \(follow.busy)，下一句 \(step)")
            XCTAssertGreaterThan(follow.changes, 3)
            XCTAssertLessThan(follow.worst, .milliseconds(120), "切句时界面卡住")
            // 单行高 40 点以上：滚动位置必须跟到当前句附近，不能靠“没滚动”换来流畅
            let offset = Self.sentenceListOffset(window)
            print("AWPERF 滚动位置 \(offset)")
            if start > 100 { XCTAssertGreaterThan(offset, CGFloat(start) * 30, "列表要跟到正在播的句子") }
        }
        await model.closeProject()
    }

    /// 窗口里最长的滚动区域（句子列表）现在滚到哪里。
    private static func sentenceListOffset(_ window: NSWindow) -> CGFloat {
        func scrolls(_ view: NSView) -> [NSScrollView] {
            ((view as? NSScrollView).map { [$0] } ?? []) + view.subviews.flatMap(scrolls)
        }
        let list = scrolls(window.contentView ?? NSView()).max {
            ($0.documentView?.frame.height ?? 0) < ($1.documentView?.frame.height ?? 0)
        }
        return list?.contentView.bounds.minY ?? 0
    }

    /// 按 30 Hz 推进播放（每次 0.1 秒音频），量每一拍主线程被占住多久。
    private func run(_ player: ChapterPlayer, _ output: AudioOutput,
                     ticks: Int) async throws -> (changes: Int, worst: Duration, busy: Double) {
        var changes = 0
        var worst = Duration.zero
        var last = player.currentSegmentID
        let cpu = MainThread.cpuSeconds()
        let begin = ContinuousClock.now
        for _ in 0..<ticks {
            if player.state == .playing { try output.renderOffline(frames: 2_400) }
            player.tick()
            if player.currentSegmentID != last { changes += 1; last = player.currentSegmentID }
            let before = ContinuousClock.now
            try await Task.sleep(for: .milliseconds(33))
            worst = max(worst, ContinuousClock.now - before - .milliseconds(33))
        }
        return (changes, worst, (MainThread.cpuSeconds() - cpu) / ((ContinuousClock.now - begin) / .seconds(1)))
    }
}
