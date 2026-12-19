// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 播放器的定时器（默认 30 Hz）。加在 RunLoop 的 common 模式里：滚动列表、展开菜单、拖窗口时
/// （eventTracking 模式）照常触发，高亮和预取不会停，也就不会断音。
@MainActor
final class PlayerTicker {
    private let interval: TimeInterval
    private let action: @MainActor () -> Void
    private var timer: Timer?

    init(interval: TimeInterval, action: @escaping @MainActor () -> Void) {
        self.interval = interval
        self.action = action
    }

    var isRunning: Bool { timer != nil }

    func start() {
        guard timer == nil else { return }
        let action = action
        let t = Timer(timeInterval: interval, repeats: true) { _ in
            MainActor.assumeIsolated { action() }
        }
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    func stop() {
        timer?.invalidate()
        timer = nil
    }
}
