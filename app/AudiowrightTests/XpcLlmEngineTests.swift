// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 假本机 LLM：按设定返回文本、抛错或一直不返回。
private final class FakeCompleter: LlmCompleting, @unchecked Sendable {
    enum Mode { case text(String), error(InferenceError), hang, stubborn }
    let mode: Mode
    private let lock = NSLock()
    private(set) var lastMaxTokens: Int?
    private(set) var cancelled = false

    init(_ mode: Mode) { self.mode = mode }

    func complete(system: String, user: String, schemaJSON: String, maxTokens: Int, temperature: Double,
                  seed: UInt64) async throws(InferenceError) -> LlmOutput {
        lock.withLock { lastMaxTokens = maxTokens }
        switch mode {
        case .text(let t):
            return LlmOutput(text: t, metadata: LlmMetadata(modelID: .qwen3_1_7B, promptTokens: 1, outputTokens: 1,
                                                            generationSeconds: 0.1, workerPeakMemoryMB: 1))
        case .error(let e):
            throw e
        case .stubborn:
            // 服务挂死：不理会取消，3 秒后才返回
            await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
                DispatchQueue.global().asyncAfter(deadline: .now() + 3) { c.resume() }
            }
            throw InferenceError(kind: .cancelled, message: "")
        case .hang:
            do { try await Task.sleep(for: .seconds(30)) } catch {
                lock.withLock { cancelled = true }
                throw InferenceError(kind: .cancelled, message: "")
            }
            throw InferenceError(kind: .generationFailed, message: "不该走到这里")
        }
    }

    var wasCancelled: Bool { lock.withLock { cancelled } }
}

final class XpcLlmEngineTests: XCTestCase {
    private func request(maxTokens: UInt32 = 512) -> LlmJsonRequest {
        LlmJsonRequest(system: "s", user: "u", schemaName: "x", schemaJson: "{}", maxTokens: maxTokens,
                       temperature: 0.3, seed: 7)
    }

    func testReturnsText() async throws {
        let fake = FakeCompleter(.text("{\"a\":1}"))
        let engine = XpcLlmEngine(client: fake)
        let out = try await engine.completeJson(request: request())
        XCTAssertEqual(out, "{\"a\":1}")
        XCTAssertEqual(fake.lastMaxTokens, 512)
    }

    func testMapsErrors() async {
        let cases: [(InferenceError.Kind, (LlmError) -> Bool)] = [
            (.cancelled, { if case .Cancelled = $0 { true } else { false } }),
            (.modelNotFound, { if case .Unavailable = $0 { true } else { false } }),
            (.serviceUnavailable, { if case .Unavailable = $0 { true } else { false } }),
            (.workerCrashed, { if case .Unavailable = $0 { true } else { false } }),
            (.modelLoadFailed, { if case .Unavailable = $0 { true } else { false } }),
            (.generationFailed, { if case .InvalidOutput = $0 { true } else { false } }),
            (.invalidRequest, { if case .Other = $0 { true } else { false } }),
        ]
        for (kind, check) in cases {
            let engine = XpcLlmEngine(client: FakeCompleter(.error(InferenceError(kind: kind, message: "原因"))))
            do {
                _ = try await engine.completeJson(request: request())
                XCTFail("\(kind) 应该抛错")
            } catch let e as LlmError {
                XCTAssertTrue(check(e), "\(kind) → \(e)")
            } catch {
                XCTFail("\(kind) 抛了别的错：\(error)")
            }
        }
    }

    func testWallClockTimeoutCancelsAndReportsUnavailable() async {
        let fake = FakeCompleter(.hang)
        let engine = XpcLlmEngine(client: fake, timeout: { _ in .milliseconds(150) })
        let start = Date()
        do {
            _ = try await engine.completeJson(request: request())
            XCTFail("应该超时")
        } catch let LlmError.Unavailable(message) {
            XCTAssertTrue(message.contains("没有生成完"), message)
        } catch {
            XCTFail("错误类型不对：\(error)")
        }
        XCTAssertLessThan(Date().timeIntervalSince(start), 5)
        for _ in 0..<50 where !fake.wasCancelled { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(fake.wasCancelled, "超时要取消底层请求")
    }

    /// 审查 I-4：服务端不配合取消时，超时也要按时返回。
    func testWallClockTimeoutReturnsEvenIfServiceIgnoresCancel() async {
        let engine = XpcLlmEngine(client: FakeCompleter(.stubborn), timeout: { _ in .milliseconds(150) })
        let start = Date()
        do {
            _ = try await engine.completeJson(request: request())
            XCTFail("应该超时")
        } catch LlmError.Unavailable {
        } catch {
            XCTFail("错误类型不对：\(error)")
        }
        XCTAssertLessThan(Date().timeIntervalSince(start), 1.5, "不能等挂死的请求返回")
    }

    func testWallClockGrowsWithMaxTokensAndIsCapped() {
        XCTAssertLessThan(XpcLlmEngine.wallClock(maxTokens: 512), XpcLlmEngine.wallClock(maxTokens: 4096))
        XCTAssertEqual(XpcLlmEngine.wallClock(maxTokens: 1_000_000), .seconds(15 * 60))
        XCTAssertGreaterThanOrEqual(XpcLlmEngine.wallClock(maxTokens: 1), .seconds(90))
    }
}
