// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 主线程上收集批次。
@MainActor
private final class BatchSink {
    var batches: [[CoreEvent]] = []
    var allOnMain = true

    func receive(_ events: [CoreEvent]) {
        allOnMain = allOnMain && Thread.isMainThread
        batches.append(events)
    }
}

@MainActor
final class EventCoalescerTests: XCTestCase {
    nonisolated private static func ready(_ i: Int) -> CoreEvent {
        .segmentReady(segmentId: Int64(i), chapterId: 1, durationMs: 10, cached: false)
    }

    func testBurstIsCoalescedInOrder() async throws {
        let sink = BatchSink()
        let coalescer = EventCoalescer { sink.receive($0) }
        let done = expectation(description: "发送完")
        Thread.detachNewThread {
            for i in 0..<3000 { coalescer.onEvent(event: Self.ready(i)) }
            done.fulfill()
        }
        await fulfillment(of: [done], timeout: 5)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertLessThanOrEqual(sink.batches.count, 10, "批次太多：\(sink.batches.count)")
        let ids = sink.batches.flatMap { $0 }.compactMap { e -> Int64? in
            if case let .segmentReady(id, _, _, _) = e { return id } else { return nil }
        }
        XCTAssertEqual(ids, (0..<3000).map(Int64.init))
        XCTAssertTrue(sink.allOnMain)
    }

    func testSeparatedEventsFlushSeparately() async throws {
        let sink = BatchSink()
        let coalescer = EventCoalescer { sink.receive($0) }
        coalescer.onEvent(event: Self.ready(1))
        try await Task.sleep(for: .milliseconds(300))
        coalescer.onEvent(event: Self.ready(2))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(sink.batches.count, 2)
    }

    func testErrorTextNotFound() {
        let text = CoreErrorText.message(ProjectError.NotFound(message: "找不到"))
        XCTAssertTrue(text.contains("外置盘"), text)
        XCTAssertEqual(CoreErrorText.message(ImportError.Corrupt(message: "坏了")), "坏了")
        XCTAssertEqual(CoreErrorText.message(RendererError.Stopped(message: "停了")), "停了")
    }
}
