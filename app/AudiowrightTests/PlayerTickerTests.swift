// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import XCTest
@testable import Audiowright

/// seg4b I3：滚动列表、打开菜单时 RunLoop 处于 eventTracking 模式，播放定时器也要照常触发。
@MainActor
final class PlayerTickerTests: XCTestCase {
    func testTicksWhileRunLoopIsTrackingEvents() {
        var count = 0
        let ticker = PlayerTicker(interval: 1.0 / 30) { count += 1 }
        ticker.start()
        defer { ticker.stop() }
        // 模拟触控板滚动 / 菜单展开：主 RunLoop 只跑 eventTracking 模式
        let deadline = Date().addingTimeInterval(0.4)
        while Date() < deadline {
            RunLoop.main.run(mode: .eventTracking, before: Date().addingTimeInterval(0.05))
        }
        XCTAssertGreaterThan(count, 5, "eventTracking 模式下定时器没有触发")
    }

    func testStopEndsTicks() {
        var count = 0
        let ticker = PlayerTicker(interval: 1.0 / 30) { count += 1 }
        ticker.start()
        ticker.stop()
        RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.2))
        XCTAssertEqual(count, 0)
        XCTAssertFalse(ticker.isRunning)
    }
}
