// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 假合成器：每个字符产出 samplesPerChar 个采样；每 10 ms 检查一次取消。
/// 文本含 FAIL 抛错，含 SLOW 时延时乘以 50。
struct FakeSynthesizer: SpeechSynthesizer {
    struct Failure: Error, CustomStringConvertible {
        var description: String { "假合成器按要求失败" }
    }

    var sampleRate: Int = 24000
    var delay: Duration = .milliseconds(10)
    var samplesPerChar: Int = 240

    func synthesize(_ job: WorkerJob) async throws -> [Float] {
        if job.text.contains("FAIL") { throw Failure() }
        let total = job.text.contains("SLOW") ? delay * 50 : delay
        let tick = Duration.milliseconds(10)
        var waited = Duration.zero
        while waited < total {
            try Task.checkCancellation()
            try await Task.sleep(for: tick)
            waited += tick
        }
        try Task.checkCancellation()
        return [Float](repeating: 0.25, count: job.text.count * samplesPerChar)
    }
}

/// 测试用的输入管道：往 stream 里喂字节。
struct MessagePipe: Sendable {
    let stream: AsyncStream<Data>
    private let continuation: AsyncStream<Data>.Continuation

    init() {
        (stream, continuation) = AsyncStream<Data>.makeStream()
    }

    func send(_ message: SchedulerToWorker) throws {
        continuation.yield(try FrameCodec.encode(message))
    }

    func sendRaw(_ data: Data) { continuation.yield(data) }
    func finish() { continuation.finish() }
}

/// 收集输出帧。用锁而不是 actor：输出回调是同步的，要保证帧顺序。
final class OutputCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var decoder = FrameDecoder()
    private var frames: [Frame] = []

    var sink: @Sendable (Data) -> Void {
        { [self] data in
            lock.lock(); defer { lock.unlock() }
            if let new = try? decoder.append(data) { frames.append(contentsOf: new) }
        }
    }

    var received: [Frame] {
        lock.lock(); defer { lock.unlock() }
        return frames
    }

    var messages: [WorkerToScheduler] {
        received.compactMap { try? FrameCodec.decode(WorkerToScheduler.self, from: $0) }
    }

    /// 等到出现满足条件的消息，返回它和它的帧；超时返回 nil。
    func wait(timeout: Duration = .seconds(2),
              where match: @Sendable (WorkerToScheduler) -> Bool) async -> (WorkerToScheduler, Frame)? {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            for frame in received {
                if let m = try? FrameCodec.decode(WorkerToScheduler.self, from: frame), match(m) { return (m, frame) }
            }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return nil
    }
}
