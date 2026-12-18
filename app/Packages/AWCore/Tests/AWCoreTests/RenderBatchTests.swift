// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest

final class RenderBatchTests: XCTestCase {
    func testSwiftEngineIsCalledFromRust() async {
        let engine = FakeTtsEngine()
        let texts = sentences(5)
        let results = await renderBatch(
            engine: engine, listener: RecordingListener(), items: items(texts), concurrency: 3, cancel: CancelToken())
        XCTAssertEqual(results.map(\.index), [0, 1, 2, 3, 4])
        for (i, r) in results.enumerated() {
            XCTAssertEqual(r.audio?.sampleCount, texts[i].count * FakeTtsEngine.samplesPerChar)
        }
    }

    func testConcurrencyFromSwiftSide() async {
        let engine = FakeTtsEngine()
        _ = await renderBatch(
            engine: engine, listener: RecordingListener(), items: items(sentences(10)), concurrency: 3, cancel: CancelToken())
        XCTAssertLessThanOrEqual(engine.peak, 3)
        XCTAssertGreaterThanOrEqual(engine.peak, 2, "没有真正并发")
    }

    func testSwiftErrorBecomesPerItemError() async {
        var texts = sentences(5)
        texts[2] = "这一句会失败"
        let engine = FakeTtsEngine(failingTexts: [texts[2]])
        let results = await renderBatch(
            engine: engine, listener: RecordingListener(), items: items(texts), concurrency: 2, cancel: CancelToken())
        XCTAssertNil(results[2].audio)
        XCTAssertEqual(results[2].error, .failed(message: "boom"))
        XCTAssertEqual(results.filter { $0.audio != nil }.count, 4)
    }

    /// Swift 抛出 EngineError 以外的错误：不能崩溃，要变成这一句的 Failed。
    func testUnrelatedSwiftErrorBecomesFailed() async {
        var texts = sentences(3)
        texts[1] = "抛出别的错误"
        let engine = FakeTtsEngine(unrelatedErrorTexts: [texts[1]])
        let results = await renderBatch(
            engine: engine, listener: RecordingListener(), items: items(texts), concurrency: 1, cancel: CancelToken())
        guard case .failed = results[1].error else {
            return XCTFail("预期 failed，实际 \(String(describing: results[1].error))")
        }
        XCTAssertNotNil(results[0].audio)
        XCTAssertNotNil(results[2].audio)
    }

    func testItemFieldsReachSwiftEngine() async {
        let engine = FakeTtsEngine()
        let batch = [
            RenderItem(text: "甲", voiceId: "qwen3:vivian", language: "chinese", seed: 11),
            RenderItem(text: "乙", voiceId: "qwen3:ryan", language: "english", seed: 22),
        ]
        _ = await renderBatch(
            engine: engine, listener: RecordingListener(), items: batch, concurrency: 1, cancel: CancelToken())
        let got = engine.received
        XCTAssertEqual(got.map(\.language), ["chinese", "english"])
        XCTAssertEqual(got.map(\.seed), [11, 22])
        XCTAssertEqual(got.map(\.voiceId), ["qwen3:vivian", "qwen3:ryan"])
    }

    func testListenerEvents() async {
        let listener = RecordingListener()
        _ = await renderBatch(
            engine: FakeTtsEngine(), listener: listener, items: items(sentences(5)), concurrency: 2, cancel: CancelToken())
        let done = listener.events.filter { if case .segmentDone = $0 { true } else { false } }
        XCTAssertEqual(done.count, 5)
    }

    /// 60 秒 24 kHz 音频跨 UniFFI 往返的额外开销（总耗时减去引擎耗时）。
    /// 实测 debug 约 12 ms、release 约 9 ms（M0 门槛 20 ms，记录在 m0-report ①）。
    /// 断言放宽到 100 ms，只拦截退回逐元素序列化（200 ms 以上）的回归，避免机器负载导致误报。
    func testLargeAudioTransferIsFast() async {
        var overheads: [Double] = []
        for _ in 0..<5 {
            let engine = FakeTtsEngine(delay: .zero, fixedSampleCount: 60 * 24_000)
            let start = ContinuousClock.now
            let results = await renderBatch(
                engine: engine, listener: RecordingListener(), items: items(["一"]), concurrency: 1, cancel: CancelToken())
            let total = ContinuousClock.now - start
            XCTAssertEqual(results[0].audio?.sampleCount, 60 * 24_000)
            let totalSeconds = Double(total.components.seconds) + Double(total.components.attoseconds) / 1e18
            overheads.append((totalSeconds - engine.engineSeconds) * 1000)
        }
        let median = overheads.sorted()[2]
        print("M0-METRIC large_audio_transfer_overhead_ms median=\(median) all=\(overheads)")
        XCTAssertLessThan(median, 100)
    }

    /// Swift 侧取消：在 withTaskCancellationHandler 里调用 CancelToken.cancel()。
    /// 第 3 次调用引擎时取消 Task，不依赖等待时间。
    func testCancellation() async {
        let token = CancelToken()
        let holder = TaskHolder()
        let engine = FakeTtsEngine(delay: .milliseconds(5)) { call in
            if call == 3 { holder.cancel() }
        }
        let listener = RecordingListener()
        let task = Task {
            await withTaskCancellationHandler {
                await renderBatch(engine: engine, listener: listener, items: items(sentences(20)), concurrency: 1, cancel: token)
            } onCancel: {
                token.cancel()
            }
        }
        holder.set(task)
        let results = await task.value
        print("M0-METRIC cancellation engine_calls=\(engine.calls) of 20")
        XCTAssertEqual(engine.calls, 3)
        XCTAssertEqual(results.count, 20)
        XCTAssertEqual(results.filter { $0.error == .cancelled }.count, 17)
        let cancelledEvents = listener.events.filter { if case .segmentCancelled = $0 { true } else { false } }
        XCTAssertEqual(cancelledEvents.count, 17)
    }
}

/// 让引擎回调能取消外层 Task（Task 创建前回调还拿不到它）。
final class TaskHolder: @unchecked Sendable {
    private let lock = NSLock()
    private var task: Task<[RenderResult], Never>?
    private var pendingCancel = false

    func set(_ task: Task<[RenderResult], Never>) {
        let cancelNow = lock.withLock {
            self.task = task
            return pendingCancel
        }
        if cancelNow { task.cancel() }
    }

    func cancel() {
        let task = lock.withLock {
            pendingCancel = true
            return self.task
        }
        task?.cancel()
    }
}
