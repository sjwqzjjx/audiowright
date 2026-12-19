// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 渲染器事件监听器：在 Rust 渲染线程上只做加锁追加（立即返回），
/// 缓冲由空变非空时调度一次延迟 flush，到点后把这段时间的事件按原顺序一批交给主线程。
final class EventCoalescer: CoreEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var buffer: [CoreEvent] = []
    private let interval: Duration
    private let deliver: @MainActor @Sendable ([CoreEvent]) -> Void

    init(interval: Duration = .milliseconds(100), deliver: @escaping @MainActor @Sendable ([CoreEvent]) -> Void) {
        self.interval = interval
        self.deliver = deliver
    }

    func onEvent(event: CoreEvent) {
        let first = lock.withLock {
            buffer.append(event)
            return buffer.count == 1
        }
        guard first else { return }
        let delay = interval
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            self?.flush()
        }
    }

    @MainActor private func flush() {
        let batch = lock.withLock {
            let taken = buffer
            buffer = []
            return taken
        }
        if !batch.isEmpty { deliver(batch) }
    }
}
