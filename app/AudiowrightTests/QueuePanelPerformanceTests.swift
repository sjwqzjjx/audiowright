// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import AWCore
import SwiftUI
import XCTest
@testable import Audiowright

/// 全书排进队列（近两千章）时，队列面板不能把主线程占满，否则点什么都慢。
@MainActor
final class QueuePanelPerformanceTests: XCTestCase {
    private static let chapters = 1_920

    func testWholeBookQueueLeavesMainThreadFree() async throws {
        let rows = (1...Self.chapters).map {
            QueuedChapter(chapterId: Int64($0), title: "第\($0)章 标题", volumeTitle: nil, ready: 0, total: 83, state: .queued)
        }
        let list = QueueChapterList(chapters: rows, hasMore: false, rendering: [1], loadMore: {}, cancel: { _ in }).frame(width: 900, height: 300)
        let window = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 900, height: 300), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: list)
        defer { window.close() }

        let opening = MainThread.cpuSeconds()
        window.orderFrontRegardless()
        window.contentView?.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(500))
        let opened = MainThread.cpuSeconds()
        let clock = ContinuousClock.now
        try await Task.sleep(for: .seconds(2))
        let busy = MainThread.cpuSeconds() - opened
        let wall = (ContinuousClock.now - clock) / .seconds(1)
        print("AWPERF 打开 \(opened - opening) 秒，之后主线程占用 \(busy / wall)，实际用时 \(wall)")
        XCTAssertLessThan(opened - opening, 0.4, "打开面板时只应建可见的行")
        XCTAssertLessThan(busy / wall, 0.25, "排队的章不应各自逐帧重绘")
    }

    /// 完整窗口里：全书入队、打开面板、全部取消都要马上有反应，取消后列表清空且不再回来。
    func testCancelAllInWholeWindowClearsPanelAtOnce() async throws {
        let tmp = try TempDir("aw-queue-cancel")
        defer { withExtendedLifetime(tmp) {} }
        let book = (1...Self.chapters).map { "第\($0)章 标题\($0)\n第\($0)章的第一句。\n第\($0)章的第二句。" }.joined(separator: "\n")
        let url = try await tmp.createProject(book + "\n")
        let settings = AppSettings(defaults: .standard, persist: false)
        let model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                             client: nil, configBox: ServiceConfigBox(settings.serviceConfig),
                             makeEngine: { FakeEngine(delay: .milliseconds(300)) })
        let window = NSWindow(contentRect: NSRect(x: 60, y: 60, width: 1_440, height: 900), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: RootView().environment(model))
        window.orderFrontRegardless()
        defer { window.close() }
        await model.open(url: url)
        let renderer = try XCTUnwrap(model.renderer, model.banner ?? "")
        await renderer.enqueueBook()

        let opening = try await Self.worstStall { model.showQueue = true }
        try await waitUntil("列出全书") {
            renderer.queueList.unfinishedCount + renderer.queueList.doneCount == Self.chapters
        }
        let first = try XCTUnwrap(renderer.queueList.rows.last)
        XCTAssertEqual(renderer.queueList.rows.count, QueueListStore.pageSize, "只加载第一页")
        renderer.cancelChapter(first.chapterId)
        XCTAssertFalse(renderer.queueList.rows.contains { $0.chapterId == first.chapterId })
        XCTAssertGreaterThan(renderer.queueList.unfinishedCount, 0)

        let cancelling = try await Self.worstStall {
            renderer.cancelAll()
            XCTAssertEqual(renderer.queueList.unfinishedCount, 0, "点下去立刻生效，不等查库")
        }
        print("AWPERF 打开面板最长卡顿 \(opening)，全部取消最长卡顿 \(cancelling)")
        XCTAssertLessThan(opening, .milliseconds(250))
        XCTAssertLessThan(cancelling, .milliseconds(250))
        XCTAssertEqual(renderer.queueList.unfinishedCount, 0, "查过库以后也不能又冒出来")
        XCTAssertTrue(renderer.queueList.unfinishedRows.isEmpty)
        let project = try XCTUnwrap(model.project).project
        let jobs = try await Task.detached { try project.queue() }.value
        XCTAssertFalse(jobs.contains { $0.state == .queued }, "数据库里也取消了")
        await model.closeProject()
    }

    /// 做完 action 后的 2.5 秒里（跨过两次查库），主线程最长被占住多久。
    private static func worstStall(_ action: () -> Void) async throws -> Duration {
        let clock = ContinuousClock()
        let begin = clock.now
        action()
        var worst = clock.now - begin
        while clock.now - begin < .milliseconds(2_500) {
            let before = clock.now
            try await Task.sleep(for: .milliseconds(5))
            worst = max(worst, clock.now - before)
        }
        return worst
    }
}

@MainActor
enum MainThread {
    /// 主线程累计用掉的 CPU 秒数（不受其他线程和其他进程影响）。
    static func cpuSeconds() -> Double {
        var info = thread_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<thread_basic_info>.size / MemoryLayout<integer_t>.size)
        let port = pthread_mach_thread_np(pthread_self())
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                thread_info(port, thread_flavor_t(THREAD_BASIC_INFO), $0, &count)
            }
        }
        XCTAssertEqual(result, KERN_SUCCESS)
        return Double(info.user_time.seconds + info.system_time.seconds)
            + Double(info.user_time.microseconds + info.system_time.microseconds) / 1e6
    }
}
