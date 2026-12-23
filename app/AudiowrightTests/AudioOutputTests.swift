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

    func testRejectsTruncatedSample() {
        XCTAssertNil(PCM.buffer(f32le: Data(count: 5), sampleRate: Self.rate))
    }

    func testStereoFramesDeinterleaveAndRejectIncompletePairs() throws {
        let interleaved: [Float] = [0.125, -0.5, 0.25, -1]
        var bytes = Data([0])
        bytes.append(interleaved.withUnsafeBytes { Data($0) })
        let unaligned = bytes.dropFirst()
        let buffer = try XCTUnwrap(PCM.buffer(f32le: unaligned, sampleRate: 48_000, channels: 2))
        XCTAssertEqual(buffer.frameLength, 2)
        XCTAssertEqual(buffer.format.channelCount, 2)
        let planes = try XCTUnwrap(buffer.floatChannelData)
        XCTAssertEqual([planes[0][0], planes[0][1]], [0.125, 0.25])
        XCTAssertEqual([planes[1][0], planes[1][1]], [-0.5, -1])
        XCTAssertNil(PCM.buffer(f32le: unaligned.dropLast(4), sampleRate: 48_000, channels: 2))
        for count: UInt32 in [0, 3, .max] {
            XCTAssertNil(PCM.buffer(f32le: unaligned, sampleRate: 48_000, channels: count))
        }
        XCTAssertNil(PCM.buffer(f32le: unaligned, sampleRate: .nan, channels: 2))
    }

    func testOfflineStereoSeparatesTonesAndCanReturnToMono() throws {
        let output = try AudioOutput(offline: true)
        defer { output.shutdown() }
        try output.prepare(sampleRate: 48_000, channels: 2)
        let phase = 2 * Double.pi / 48_000
        var samples: [Float] = []
        for i in 0..<24_000 {
            samples.append(Float(0.3 * sin(phase * 440 * Double(i))))
            samples.append(Float(0.3 * sin(phase * 880 * Double(i))))
        }
        let stereo = try XCTUnwrap(PCM.buffer(f32le: samples.withUnsafeBytes { Data($0) },
                                              sampleRate: 48_000, channels: 2))
        XCTAssertEqual(stereo.frameLength, 24_000)
        output.schedule(stereo)
        try output.play()
        for _ in 0..<3 { try output.renderOffline(frames: 4_800) }
        let rendered = try XCTUnwrap(output.offlineBuffer)
        XCTAssertEqual(rendered.format.channelCount, 2)
        XCTAssertEqual(rendered.frameLength, 4_800)
        let channels = try XCTUnwrap(rendered.floatChannelData)
        func magnitude(_ channel: Int, _ frequency: Double) -> Double {
            var real = 0.0, imaginary = 0.0
            for i in 0..<4_800 {
                let sample = Double(channels[channel][i])
                let angle = frequency * phase * Double(i)
                real += sample * cos(angle)
                imaginary += sample * sin(angle)
            }
            return hypot(real, imaginary) / 2_400
        }
        XCTAssertGreaterThan(magnitude(0, 440), 0.1)
        XCTAssertGreaterThan(magnitude(1, 880), 0.1)
        XCTAssertLessThan(magnitude(0, 880), 0.001)
        XCTAssertLessThan(magnitude(1, 440), 0.001)
        XCTAssertEqual(output.playedFrames, 14_400)
        try output.prepare(sampleRate: Self.rate)
        XCTAssertEqual(output.channels, 1)
        XCTAssertEqual(output.playedFrames, 0)
        output.schedule(sine(seconds: 0.5))
        try output.play()
        try output.renderOffline(frames: 2_400)
        XCTAssertGreaterThan(output.playedFrames, 0)
    }

    func testResetDropsPrefetchedStereoAndPausePreservesPosition() throws {
        let output = try AudioOutput(offline: true)
        defer { output.shutdown() }
        try output.prepare(sampleRate: 48_000, channels: 2)
        for value: Float in [0.25, -0.125] {
            output.reset()
            let pcm = [Float](repeating: value, count: 48_000)
            output.schedule(try XCTUnwrap(PCM.buffer(f32le: pcm.withUnsafeBytes { Data($0) },
                                                     sampleRate: 48_000, channels: 2)))
            try output.play()
            try output.renderOffline(frames: 1_123)
            let buffer = try XCTUnwrap(output.offlineBuffer)
            let plane = try XCTUnwrap(buffer.floatChannelData)[0]
            XCTAssertEqual(plane[0], value, accuracy: 0.0001)
            XCTAssertEqual(plane[1_122], value, accuracy: 0.0001)
            output.pause()
            try output.renderOffline(frames: 512)
            XCTAssertEqual(output.playedFrames, 1_123)
            XCTAssertEqual(plane[511], 0, accuracy: 0.0001)
            try output.play()
            try output.renderOffline(frames: 333)
            XCTAssertEqual(output.playedFrames, 1_456)
            XCTAssertEqual(plane[0], value, accuracy: 0.0001)
        }
    }

    func testChangingSpeedDuringPlaybackKeepsScheduledAudio() throws {
        let output = try AudioOutput(offline: true)
        defer { output.shutdown() }
        output.schedule(sine(seconds: 3))
        try output.play()
        try output.renderOffline(frames: 2_400)
        output.rate = 2
        for _ in 0..<3 { try output.renderOffline(frames: 2_400) }
        XCTAssertGreaterThan(output.playedFrames, 13_000)
        output.rate = 1
        try output.renderOffline(frames: 2_400)
        XCTAssertGreaterThan(output.playedFrames, 15_000)
        let plane = try XCTUnwrap(output.offlineBuffer?.floatChannelData)[0]
        XCTAssertGreaterThan((0..<2_400).map { abs(plane[$0]) }.max() ?? 0, 0.1)
    }
}
