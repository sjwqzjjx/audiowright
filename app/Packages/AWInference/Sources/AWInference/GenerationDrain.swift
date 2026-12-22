// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 读取上游流式生成（mlx-audio-swift `generateStream`），让取消既快又安全。
///
/// 上游的形态：生产者是流内部的非结构化 `Task`，每个生成步开头 `Task.checkCancellation()`；
/// 流终止（消费者被取消或提前退出）时 `onTermination` 取消生产者。问题在于消费者拿不到生产者的句柄，
/// 流终止后 `next()` 立即返回，生产者却可能还在跑最后一步、重置解码器状态——此时归还模型就会与下一句并发。
///
/// 这里的做法：
/// 1. 外层用 `withTaskCancellationHandler` 把取消转给内层读取任务，内层的 `next()` 被取消 → 流终止
///    → 上游取消生产者，生产者在下一个生成步开头退出（一个流式块之内）。
/// 2. 生产者退出的信号借任务局部值传递：读取时绑定一个哨兵对象，上游 `Task {}` 创建时会继承（并持有）
///    当前任务的任务局部值，生产者任务结束时随之释放；哨兵的 deinit 打开闩锁。
///    等闩锁打开才返回，保证“生成真正结束才归还模型”。上游现有的固定种子
///    （`withRandomState` 也是任务局部值）同样依赖这一继承。
///
/// 若上游改用 `Task.detached`，哨兵不会被继承，等待会提前结束（退化成不等生产者）；
/// 若生产者忽略取消，等待不会结束，由调度者在 cancelGrace 后回收进程。
public enum GenerationDrain {
    @TaskLocal static var sentinel: ProducerSentinel?

    public static func collect<Event, Output: Sendable>(
        into initial: Output,
        stream makeStream: @escaping @Sendable () -> AsyncThrowingStream<Event, Error>,
        reduce: @escaping @Sendable (inout Output, Event) async throws -> Void
    ) async throws -> Output {
        let latch = ExitLatch()
        let reader = Task<Output, Error> {
            try await $sentinel.withValue(ProducerSentinel(latch)) {
                try Task.checkCancellation()
                var output = initial
                for try await event in makeStream() {
                    try await reduce(&output, event)
                }
                // 被取消时 next() 返回 nil 而不抛错，这里补上。
                try Task.checkCancellation()
                return output
            }
        }
        return try await withTaskCancellationHandler {
            let result = await reader.result
            await latch.wait()
            try Task.checkCancellation()
            return try result.get()
        } onCancel: {
            reader.cancel()
        }
    }
}

/// 只由任务局部值持有；最后一个持有者（读取任务的绑定或生产者任务）释放时打开闩锁。
final class ProducerSentinel: Sendable {
    private let latch: ExitLatch

    init(_ latch: ExitLatch) { self.latch = latch }

    deinit { latch.open() }
}

/// 一次性闩锁：open 可以先于 wait 发生。
final class ExitLatch: @unchecked Sendable {
    private let lock = NSLock()
    private var isOpen = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    func open() {
        let pending: [CheckedContinuation<Void, Never>] = lock.withLock {
            isOpen = true
            defer { waiters = [] }
            return waiters
        }
        for waiter in pending { waiter.resume() }
    }

    func wait() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let resumeNow: Bool = lock.withLock {
                if isOpen { return true }
                waiters.append(continuation)
                return false
            }
            if resumeNow { continuation.resume() }
        }
    }
}
