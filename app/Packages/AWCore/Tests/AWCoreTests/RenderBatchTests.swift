// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest

final class RenderBatchTests: XCTestCase {
    func testSwiftEngineIsCalledFromRust() async {
        let engine = FakeTtsEngine()
        let texts = sentences(5)
        let results = await renderBatch(
            engine: engine, listener: RecordingListener(), texts: texts, concurrency: 3, cancel: CancelToken())
        XCTAssertEqual(results.map(\.index), [0, 1, 2, 3, 4])
        for (i, r) in results.enumerated() {
            XCTAssertEqual(r.audio?.sampleCount, texts[i].count * FakeTtsEngine.samplesPerChar)
        }
    }

    func testConcurrencyFromSwiftSide() async {
        let engine = FakeTtsEngine()
        _ = await renderBatch(
            engine: engine, listener: RecordingListener(), texts: sentences(10), concurrency: 3, cancel: CancelToken())
        XCTAssertLessThanOrEqual(engine.peak, 3)
        XCTAssertGreaterThanOrEqual(engine.peak, 2, "没有真正并发")
    }

    func testSwiftErrorBecomesPerItemError() async {
        var texts = sentences(5)
        texts[2] = "这一句会失败"
        let engine = FakeTtsEngine(failingTexts: [texts[2]])
        let results = await renderBatch(
            engine: engine, listener: RecordingListener(), texts: texts, concurrency: 2, cancel: CancelToken())
        XCTAssertNil(results[2].audio)
        XCTAssertTrue(results[2].error?.contains("boom") ?? false, "实际：\(String(describing: results[2].error))")
        XCTAssertEqual(results.filter { $0.audio != nil }.count, 4)
    }

    func testListenerEvents() async {
        let listener = RecordingListener()
        _ = await renderBatch(
            engine: FakeTtsEngine(), listener: listener, texts: sentences(5), concurrency: 2, cancel: CancelToken())
        let done = listener.events.filter { if case .segmentDone = $0 { true } else { false } }
        XCTAssertEqual(done.count, 5)
    }

    /// 60 秒 24 kHz 音频跨 UniFFI 传回来，额外开销（总耗时减去引擎耗时）中位数 < 20 ms。
    func testLargeAudioTransferIsFast() async {
        var overheads: [Double] = []
        for _ in 0..<5 {
            let engine = FakeTtsEngine(delay: .zero, fixedSampleCount: 60 * 24_000)
            let start = ContinuousClock.now
            let results = await renderBatch(
                engine: engine, listener: RecordingListener(), texts: ["一"], concurrency: 1, cancel: CancelToken())
            let total = ContinuousClock.now - start
            XCTAssertEqual(results[0].audio?.sampleCount, 60 * 24_000)
            let totalSeconds = Double(total.components.seconds) + Double(total.components.attoseconds) / 1e18
            overheads.append((totalSeconds - engine.engineSeconds) * 1000)
        }
        let median = overheads.sorted()[2]
        print("M0-METRIC large_audio_transfer_overhead_ms median=\(median) all=\(overheads)")
        XCTAssertLessThan(median, 20)
    }

    /// Swift 侧取消：在 withTaskCancellationHandler 里调用 CancelToken.cancel()，Rust 不再启动新句子。
    func testCancellation() async {
        let engine = FakeTtsEngine(delay: .milliseconds(30))
        let token = CancelToken()
        let task = Task {
            await withTaskCancellationHandler {
                await renderBatch(
                    engine: engine, listener: RecordingListener(), texts: sentences(20), concurrency: 2, cancel: token)
            } onCancel: {
                token.cancel()
            }
        }
        try? await Task.sleep(for: .milliseconds(50))
        task.cancel()
        let results = await task.value
        print("M0-METRIC cancellation engine_calls=\(engine.calls) of 20")
        XCTAssertLessThan(engine.calls, 20)
        XCTAssertTrue(results.contains { $0.error == "cancelled" })
        XCTAssertEqual(results.count, 20)
    }
}
