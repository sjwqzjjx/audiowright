// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import AWCore
import SwiftUI
import XCTest
@testable import Audiowright

/// 队列面板按需加载：总数完整、每次只多读一页、滚到底自动加载。
@MainActor
final class QueueListStoreTests: XCTestCase {
    private static let chapters = 120
    private var tmp: TempDir!
    private var controller: RenderController!
    private var list: QueueListStore { controller.queueList }

    /// 渲染器暂停着，全书都在排队。
    override func setUp() async throws {
        tmp = try TempDir("aw-queue-list")
        let book = (1...Self.chapters).map { "第\($0)章 标题\($0)\n第\($0)章的第一句。" }.joined(separator: "\n")
        let url = try await tmp.createProject(book + "\n")
        let store = try await ProjectStore.open(url: url)
        controller = RenderController(store: store, engine: FakeEngine(),
                                      profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let project = store.project
        let started = await controller.start()
        XCTAssertTrue(started)
        controller.pause()
        await controller.enqueueBook(resuming: false)
        XCTAssertEqual(try project.queue().count, Self.chapters)
        list.isVisible = true
        try await waitUntil("读到第一页") { self.list.unfinishedCount == Self.chapters }
    }

    override func tearDown() async throws {
        await controller.shutdown()
        controller = nil
        tmp = nil
    }

    func testLoadsOnePageAtATimeUntilEnd() async throws {
        XCTAssertEqual(list.rows.count, 50)
        list.loadMore()
        list.loadMore()
        XCTAssertEqual(list.limit, 100, "上一页还没读到时不重复加")
        try await waitUntil("第二页") { self.list.rows.count == 100 }
        list.loadMore()
        try await waitUntil("全部") { self.list.rows.count == Self.chapters }
        XCTAssertFalse(list.hasMore)
        XCTAssertEqual(Set(list.rows.map(\.chapterId)).count, Self.chapters, "没有重复")
        list.loadMore()
        XCTAssertEqual(list.limit, 150)
    }

    func testSwitchingTabRestartsFromFirstPage() async throws {
        list.loadMore()
        try await waitUntil("第二页") { self.list.rows.count == 100 }
        list.tab = .done
        XCTAssertTrue(list.rows.isEmpty)
        XCTAssertEqual(list.count(.unfinished), Self.chapters)
        list.tab = .unfinished
        XCTAssertEqual(list.rows.count, 50)
    }

    func testCancellingUpdatesTotalAtOnce() async throws {
        let victim = try XCTUnwrap(list.rows.last).chapterId
        controller.cancelChapter(victim)
        XCTAssertEqual(list.unfinishedCount, Self.chapters - 1)
        XCTAssertFalse(list.rows.contains { $0.chapterId == victim })
        try await waitUntil("查库后补满一页") { self.list.rows.count == 50 }
        XCTAssertEqual(list.unfinishedCount, Self.chapters - 1)
        XCTAssertFalse(list.rows.contains { $0.chapterId == victim })
    }

    func testSelectedChapterIsListedFirst() async throws {
        let last = try XCTUnwrap(controller.store.chapters.last).id
        list.pinned = { [last] }
        list.refresh(immediately: true)
        try await waitUntil("排到最前") { self.list.rows.first?.chapterId == last }
    }

    func testScrollingToBottomLoadsNextPage() async throws {
        let window = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 900, height: 300), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Harness(list: list).frame(width: 900, height: 300))
        window.orderFrontRegardless()
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(list.limit, 50, "没滚动时不加载后面的")
        let scroll = try XCTUnwrap(window.contentView?.firstDescendant(NSScrollView.self))
        let bottom = (scroll.documentView?.frame.height ?? 0) - scroll.contentView.bounds.height
        XCTAssertGreaterThan(bottom, 0)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: bottom))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await waitUntil("滚到底加载第二页") { self.list.rows.count == 100 }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(list.rows.count, 100, "只多加载一页")
    }

    private struct Harness: View {
        let list: QueueListStore
        var body: some View {
            QueueChapterList(chapters: list.rows, hasMore: list.hasMore, rendering: [],
                             loadMore: { list.loadMore() }, cancel: { _ in })
        }
    }
}

private extension NSView {
    func firstDescendant<T: NSView>(_ type: T.Type) -> T? {
        for view in subviews {
            if let hit = view as? T ?? view.firstDescendant(type) { return hit }
        }
        return nil
    }
}
