// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
@testable import AWInference

/// 记录生产者是否已经退出（线程安全）。
private final class ProducerProbe: @unchecked Sendable {
    private let lock = NSLock()
    private var exitedFlag = false
    private var stepsRun = 0

    var exited: Bool { lock.withLock { exitedFlag } }
    var steps: Int { lock.withLock { stepsRun } }
    func markExited() { lock.withLock { exitedFlag = true } }
    func step() { lock.withLock { stepsRun += 1 } }
}

private struct Boom: Error {}

/// 模拟一次不可中断的阻塞计算（MLX 的 eval / item 是同步阻塞的）。
private func blockingWork(_ seconds: TimeInterval) {
    usleep(useconds_t(seconds * 1_000_000))
}

/// 仿照 mlx-audio-swift `Qwen3TTSModel.makeGenerationStream`：生产者是独立的非结构化 Task，
/// 每步开头检查取消、步内是不可中断的阻塞计算；流终止时 onTermination 取消生产者。
/// `tail` 模拟取消后生产者退出前还要做的阻塞收尾（例如重置解码器状态）。
private func upstreamLikeStream(steps: Int, step: TimeInterval, tail: TimeInterval = 0,
                                failAt: Int? = nil, probe: ProducerProbe)
    -> AsyncThrowingStream<Int, Error>
{
    let (stream, continuation) = AsyncThrowingStream<Int, Error>.makeStream()
    let task = Task { @Sendable in
        defer { probe.markExited() }
        do {
            for index in 0 ..< steps {
                try Task.checkCancellation()
                if index == failAt { throw Boom() }
                blockingWork(step)
                probe.step()
                continuation.yield(index)
            }
            continuation.finish()
        } catch {
            blockingWork(tail)
            continuation.finish(throwing: error)
        }
    }
    continuation.onTermination = { @Sendable _ in task.cancel() }
    return stream
}

private func collect(_ probe: ProducerProbe, steps: Int, step: TimeInterval, tail: TimeInterval = 0,
                     failAt: Int? = nil) async throws -> [Int] {
    try await GenerationDrain.collect(into: [Int]()) {
        upstreamLikeStream(steps: steps, step: step, tail: tail, failAt: failAt, probe: probe)
    } reduce: { output, event in
        output.append(event)
    }
}

struct GenerationDrainTests {
    @Test func completesAndWaitsForProducer() async throws {
        let probe = ProducerProbe()
        let output = try await collect(probe, steps: 5, step: 0.005)
        #expect(output == [0, 1, 2, 3, 4])
        #expect(probe.exited)
    }

    @Test func producerErrorPropagatesAfterExit() async throws {
        let probe = ProducerProbe()
        await #expect(throws: Boom.self) {
            _ = try await collect(probe, steps: 10, step: 0.005, tail: 0.1, failAt: 3)
        }
        #expect(probe.exited)
    }

    /// 取消要在一个生成步内生效，而且返回前生产者已经真正退出（不会与下一句并发使用模型）。
    @Test func cancellationStopsProducerPromptlyAndWaitsForExit() async throws {
        let probe = ProducerProbe()
        let clock = ContinuousClock()
        let start = clock.now
        // 不取消的话要跑 1000 × 20 ms = 20 秒。
        let task = Task { try await collect(probe, steps: 1000, step: 0.02, tail: 0.3) }
        try await Task.sleep(for: .milliseconds(150))
        task.cancel()
        let result = await task.result
        let elapsed = clock.now - start
        #expect(throws: CancellationError.self) { try result.get() }
        #expect(probe.exited, "返回时生产者必须已经退出")
        #expect(elapsed >= .milliseconds(450), "必须等生产者收尾（tail 300 ms）")
        #expect(elapsed < .seconds(2), "取消必须在很短时间内生效，实际 \(elapsed)")
        #expect(probe.steps < 30)
    }

    @Test func cancelledBeforeStartDoesNotHang() async throws {
        let probe = ProducerProbe()
        let gate = AsyncStream<Void>.makeStream()
        let task = Task {
            for await _ in gate.stream {}
            return try await collect(probe, steps: 1000, step: 0.02)
        }
        task.cancel()
        gate.continuation.finish()
        let result = await task.result
        #expect(throws: CancellationError.self) { try result.get() }
        #expect(probe.steps == 0)
    }
}
