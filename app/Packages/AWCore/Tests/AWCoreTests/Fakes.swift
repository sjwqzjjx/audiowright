// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

struct UnrelatedSwiftError: Error {}

/// 测试用 TTS 引擎：每个字 240 个采样；可配置失败的句子、每次耗时、返回的采样数。
/// 所有计数都在锁内读写。
final class FakeTtsEngine: TtsEngine, @unchecked Sendable {
    static let samplesPerChar = 240

    private let lock = NSLock()
    private var inFlight = 0
    private var _peak = 0
    private var _calls = 0
    private var _engineSeconds: Double = 0
    private var _received: [TtsRequest] = []

    var peak: Int { lock.withLock { _peak } }
    var calls: Int { lock.withLock { _calls } }
    var received: [TtsRequest] { lock.withLock { _received } }
    var engineSeconds: Double { lock.withLock { _engineSeconds } }

    let delay: Duration
    let failingTexts: Set<String>
    let unrelatedErrorTexts: Set<String>
    let fixedSampleCount: Int?
    /// 每次调用开始时回调（参数是第几次调用，从 1 开始），用来在确定的时机触发取消。
    let onCall: @Sendable (Int) -> Void

    init(
        delay: Duration = .milliseconds(20),
        failingTexts: Set<String> = [],
        unrelatedErrorTexts: Set<String> = [],
        fixedSampleCount: Int? = nil,
        onCall: @escaping @Sendable (Int) -> Void = { _ in }
    ) {
        self.delay = delay
        self.failingTexts = failingTexts
        self.unrelatedErrorTexts = unrelatedErrorTexts
        self.fixedSampleCount = fixedSampleCount
        self.onCall = onCall
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let start = ContinuousClock.now
        let call = lock.withLock {
            _calls += 1
            _received.append(req)
            inFlight += 1
            _peak = max(_peak, inFlight)
            return _calls
        }
        onCall(call)
        try? await Task.sleep(for: delay)
        lock.withLock { inFlight -= 1 }
        if failingTexts.contains(req.text) {
            throw EngineError.Failed(message: "boom")
        }
        if unrelatedErrorTexts.contains(req.text) {
            throw UnrelatedSwiftError()
        }
        let n = fixedSampleCount ?? req.text.count * Self.samplesPerChar
        let samples = [Float](repeating: 0.25, count: n)
        let elapsed = ContinuousClock.now - start
        lock.withLock { _engineSeconds += Double(elapsed.components.attoseconds) / 1e18 + Double(elapsed.components.seconds) }
        return TtsAudio(sampleRate: 24_000, modelId: "fake-model", floatSamples: samples)
    }
}

final class RecordingListener: CoreEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [CoreEvent] = []

    var events: [CoreEvent] { lock.withLock { recorded } }

    func onEvent(event: CoreEvent) {
        lock.withLock { recorded.append(event) }
    }
}

func sentences(_ n: Int) -> [String] {
    (0..<n).map { "第\($0)句话" }
}

/// 文本转 RenderItem：声音固定 qwen3:vivian、语言 chinese，seed 用序号。
func items(_ texts: [String]) -> [RenderItem] {
    texts.enumerated().map {
        RenderItem(text: $1, voiceId: "qwen3:vivian", language: "chinese", seed: UInt64($0))
    }
}
