// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 测试用 TTS 引擎：每个字 240 个采样；可配置失败的句子、每次耗时、返回的采样数。
final class FakeTtsEngine: TtsEngine, @unchecked Sendable {
    static let samplesPerChar = 240

    private let lock = NSLock()
    private var inFlight = 0
    private(set) var peak = 0
    private(set) var calls = 0
    private(set) var engineSeconds: Double = 0

    let delay: Duration
    let failingTexts: Set<String>
    let fixedSampleCount: Int?

    init(delay: Duration = .milliseconds(20), failingTexts: Set<String> = [], fixedSampleCount: Int? = nil) {
        self.delay = delay
        self.failingTexts = failingTexts
        self.fixedSampleCount = fixedSampleCount
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let start = ContinuousClock.now
        lock.withLock {
            calls += 1
            inFlight += 1
            peak = max(peak, inFlight)
        }
        try? await Task.sleep(for: delay)
        lock.withLock { inFlight -= 1 }
        if failingTexts.contains(req.text) {
            throw EngineError.Failed(message: "boom")
        }
        let n = fixedSampleCount ?? req.text.count * Self.samplesPerChar
        let samples = [Float](repeating: 0.25, count: n)
        let elapsed = ContinuousClock.now - start
        lock.withLock { engineSeconds += Double(elapsed.components.attoseconds) / 1e18 + Double(elapsed.components.seconds) }
        return TtsAudio(sampleRate: 24_000, floatSamples: samples)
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
