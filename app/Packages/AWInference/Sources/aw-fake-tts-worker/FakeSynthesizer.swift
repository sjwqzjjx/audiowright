// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInference
import AWWorkerProtocol

/// 假合成器：每个字符产出 samplesPerChar 个采样，每个字符延时 perCharDelay。
/// 文本含 FAIL 抛错；含 crashOn 时 abort()。stdout 只留给协议帧，这里不打印。
struct FakeSynthesizer: SpeechSynthesizer {
    struct Failure: Error, CustomStringConvertible {
        var description: String { "假合成器按要求失败" }
    }

    var sampleRate: Int = 24000
    var samplesPerChar: Int = 240
    var perCharDelay: Duration = .milliseconds(1)
    var crashOn: String?

    func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] {
        if let crashOn, !crashOn.isEmpty, job.text.contains(crashOn) { abort() }
        if job.text.contains("FAIL") { throw Failure() }
        for _ in job.text {
            try Task.checkCancellation()
            try await Task.sleep(for: perCharDelay)
        }
        await firstAudio()
        return [Float](repeating: 0.25, count: job.text.count * samplesPerChar)
    }
}
