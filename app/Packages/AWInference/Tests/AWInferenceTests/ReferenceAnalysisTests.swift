// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
@testable import AWInference

struct ReferenceAnalysisTests {
    @Test func rejectInvalidAndSilent() {
        for value: Float in [0, .nan, .infinity] {
            #expect(throws: (any Error).self) {
                try ReferenceAnalysis.select(Array(repeating: value, count: 240_000))
            }
        }
    }

    @Test func selectsSpeechTrimsAndNormalizes() throws {
        let gap = [Float](repeating: 0, count: 96_000)
        let tone = (0..<288_000).map { Float(sin(Double($0) * 0.051)) * 0.1 }
        let samples = gap + tone + gap
        let clip = try ReferenceAnalysis.select(samples, speech: [96_000..<384_000])
        #expect(clip.range.count < 7 * 48_000)
        #expect(clip.range.contains(100_000))
        #expect(!clip.noisy)
        #expect(throws: (any Error).self) { try ReferenceAnalysis.select(samples, speech: []) }
        let result = try ReferenceAnalysis.normalize(tone)
        #expect(result.count == tone.count)
        #expect(result.max()! < 0.95 && result.max()! > 0.11)
    }

    @Test func selectsCleanSectionAndFlagsNoise() throws {
        let clean = [Float](repeating: 0.2, count: 6 * 48_000)
        let loud = [Float](repeating: 1, count: clean.count)
        let gap = [Float](repeating: 0.04, count: 2 * 48_000)
        let start = loud.count + gap.count
        let clip = try ReferenceAnalysis.select(loud + gap + clean, speech: [0..<loud.count, start..<(start + clean.count)])
        #expect(clip.range.lowerBound >= loud.count)
        #expect(clip.noisy)
        #expect(clip.range.count <= 30 * 48_000)
    }

    @Test func consentRequiresEntireStatementAndExactChallenge() {
        #expect(VoiceChallenge.matches("我同意用我的声音制作有声书，零一九八五二。", code: "019852"))
        #expect(!VoiceChallenge.matches("录音019852", code: "019852"))
        #expect(!VoiceChallenge.matches("我不同意用我的声音制作有声书019852", code: "019852"))
        #expect(!VoiceChallenge.matches("我同意用我的声音制作有声书019853", code: "019852"))
        #expect(!VoiceChallenge.matches("我同意用我的声音制作有声书", code: ""))
    }
}
