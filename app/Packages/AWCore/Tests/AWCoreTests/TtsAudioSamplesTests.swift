// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest

final class TtsAudioSamplesTests: XCTestCase {
    func testFloatSamplesRoundTrip() {
        let samples: [Float] = [0, 1, -1, 0.5, .leastNormalMagnitude]
        let audio = TtsAudio(sampleRate: 24_000, modelId: "fake-model", floatSamples: samples)
        XCTAssertEqual(audio.pcmF32le.count, samples.count * 4)
        XCTAssertEqual(audio.floatSamples, samples)
        XCTAssertEqual(audio.sampleCount, 5)
    }

    func testModelIdIsKept() {
        let audio = TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b", floatSamples: [0.1])
        XCTAssertEqual(audio.modelId, "qwen3-tts-0.6b")
    }

    func testBytesAreLittleEndian() {
        let audio = TtsAudio(sampleRate: 24_000, modelId: "fake-model", floatSamples: [1.0])
        XCTAssertEqual([UInt8](audio.pcmF32le), [0x00, 0x00, 0x80, 0x3F])
    }

    func testTrailingPartialSampleIsIgnored() {
        var bytes = TtsAudio(sampleRate: 24_000, modelId: "fake-model", floatSamples: [0.25, 0.5]).pcmF32le
        bytes.append(0xFF)
        let audio = TtsAudio(sampleRate: 24_000, modelId: "fake-model", pcmF32le: bytes)
        XCTAssertEqual(audio.sampleCount, 2)
        XCTAssertEqual(audio.floatSamples, [0.25, 0.5])
    }
}
