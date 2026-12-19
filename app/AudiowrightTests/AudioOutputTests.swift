// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 播放输出层：离线手动渲染下排 buffer、计已播样本、倍速。

import AVFoundation
import XCTest
@testable import Audiowright

@MainActor
final class AudioOutputTests: XCTestCase {
    private static let rate = 24_000.0

    private func sine(seconds: Double) -> AVAudioPCMBuffer {
        let samples = (0..<Int(seconds * Self.rate)).map { Float(0.2 * sin(Double($0) * 2 * .pi * 440 / Self.rate)) }
        return PCM.buffer(f32le: samples.withUnsafeBufferPointer { Data(buffer: $0) }, sampleRate: Self.rate)!
    }

    func testPcmBufferFromData() throws {
        let values: [Float] = [0.5, -1, 0.25]
        let buffer = try XCTUnwrap(PCM.buffer(f32le: values.withUnsafeBufferPointer { Data(buffer: $0) },
                                              sampleRate: Self.rate))
        XCTAssertEqual(buffer.frameLength, 3)
        XCTAssertEqual(buffer.format.sampleRate, Self.rate)
        XCTAssertEqual((0..<3).map { buffer.floatChannelData![0][$0] }, values)
        XCTAssertNil(PCM.buffer(f32le: Data(), sampleRate: Self.rate))
    }

    func testOfflineRenderAdvancesPlayedFrames() throws {
        let output = try AudioOutput(offline: true)
        output.schedule(sine(seconds: 0.5))
        output.schedule(sine(seconds: 0.5))
        try output.play()
        for _ in 0..<4 { _ = try output.renderOffline(frames: 6_000) }
        XCTAssertEqual(Double(output.playedFrames), 24_000, accuracy: 2_048)  // 渲染按 1024 帧切片并多拉一片
        output.reset()
        XCTAssertEqual(output.playedFrames, 0)
    }

    func testRateChangesSourceConsumption() throws {
        let output = try AudioOutput(offline: true)
        output.rate = 2
        output.schedule(sine(seconds: 2))
        try output.play()
        for _ in 0..<4 { _ = try output.renderOffline(frames: 6_000) }
        // 输出 1 秒，2 倍速消耗约 2 秒源样本（时间伸缩有少量延迟）
        XCTAssertEqual(Double(output.playedFrames), 48_000, accuracy: 4_096)
    }
}
