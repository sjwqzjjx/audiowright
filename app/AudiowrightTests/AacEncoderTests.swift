// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AudioToolbox
import XCTest
@testable import Audiowright

final class AacEncoderTests: XCTestCase {
    private static let sampleRate = 24_000.0

    private static func sine(seconds: Double, frequency: Double = 1000, amplitude: Float = 0.3) -> [Float] {
        let n = Int(seconds * sampleRate)
        return (0..<n).map { i in
            amplitude * Float(sin(2 * Double.pi * frequency * Double(i) / sampleRate))
        }
    }

    /// 3 秒正弦分 10 块喂进去，再 finish。
    private static func encodeThreeSeconds() throws -> (AacEncoder, [Data]) {
        let encoder = try AacEncoder(sampleRate: sampleRate, bitrateKbps: 64)
        let pcm = sine(seconds: 3)
        var frames: [Data] = []
        let chunk = pcm.count / 10
        for start in stride(from: 0, to: pcm.count, by: chunk) {
            frames += try encoder.encode(Array(pcm[start..<min(start + chunk, pcm.count)]))
        }
        frames += try encoder.finish()
        return (encoder, frames)
    }

    func testEncodesThreeSecondSineToExpectedFrames() throws {
        let (_, frames) = try Self.encodeThreeSeconds()
        // 72000 个样本 = 70.3 帧；AAC 编码器还有 2112 个样本的前导（priming），
        // 所以 ceil((72000 + 2112) / 1024) = 73 帧左右
        XCTAssertTrue((71...74).contains(frames.count), "帧数 \(frames.count)")
        for frame in frames {
            XCTAssertFalse(frame.isEmpty)
            XCTAssertLessThan(frame.count, 2048)
        }
        Self.dumpIfRequested(frames)
    }

    /// 纯正弦很好压，看不出码率；用伪随机噪声检查 64 kbps 确实生效（3 s ≈ 24 KB）。
    func testBitrateIsApplied() throws {
        let encoder = try AacEncoder(sampleRate: Self.sampleRate, bitrateKbps: 64)
        var seed: UInt32 = 12345
        let noise: [Float] = (0..<72_000).map { _ in
            seed = seed &* 1_664_525 &+ 1_013_904_223
            return (Float(seed >> 8) / Float(1 << 24) - 0.5) * 0.5
        }
        let frames = try encoder.encode(noise) + encoder.finish()
        let total = frames.reduce(0) { $0 + $1.count }
        XCTAssertTrue((16_000...32_000).contains(total), "总字节 \(total)")
    }

    func testAudioSpecificConfigMono24k() throws {
        let encoder = try AacEncoder(sampleRate: Self.sampleRate, bitrateKbps: 64)
        XCTAssertEqual([UInt8](encoder.audioSpecificConfig), [0x13, 0x08])
    }

    func testParsesAudioSpecificConfigFromEsdsCookie() {
        let cookie: [UInt8] = [
            0x03, 0x80, 0x80, 0x80, 0x22, 0x00, 0x00, 0x00,
            0x04, 0x80, 0x80, 0x80, 0x14, 0x40, 0x14, 0x00, 0x18, 0x00, 0x00, 0x00, 0xFA, 0x00, 0x00, 0x00, 0xFA, 0x00,
            0x05, 0x80, 0x80, 0x80, 0x02, 0x13, 0x08,
            0x06, 0x80, 0x80, 0x80, 0x01, 0x02,
        ]
        XCTAssertEqual(AacEncoder.audioSpecificConfig(fromCookie: Data(cookie)), Data([0x13, 0x08]))
        XCTAssertNil(AacEncoder.audioSpecificConfig(fromCookie: Data([0x03, 0x05])))
    }

    func testEncodeAfterFinishThrows() throws {
        let encoder = try AacEncoder(sampleRate: Self.sampleRate, bitrateKbps: 64)
        _ = try encoder.encode(Self.sine(seconds: 0.5))
        _ = try encoder.finish()
        XCTAssertThrowsError(try encoder.encode([0, 0, 0])) { error in
            XCTAssertEqual(error as? AacEncoderError, .finished)
        }
    }

    func testRejectsUnsupportedFormat() {
        XCTAssertThrowsError(try AacEncoder(sampleRate: 23_000, bitrateKbps: 64))
        XCTAssertThrowsError(try AacEncoder(sampleRate: 24_000, channels: 3, bitrateKbps: 64))
    }

    /// 编出来的帧能被 AudioToolbox 解码回非静音的 PCM。
    func testFramesDecodeBackToSignal() throws {
        let (encoder, frames) = try Self.encodeThreeSeconds()
        let pcm = try AacDecoderForTests.decode(frames: frames, sampleRate: Self.sampleRate,
                                                cookieASC: encoder.audioSpecificConfig)
        XCTAssertGreaterThan(pcm.count, 60_000)
        let rms = sqrt(pcm.reduce(0) { $0 + Double($1 * $1) } / Double(pcm.count))
        // 0.3 振幅正弦的 RMS ≈ 0.21；前导部分是静音，所以整体略低
        XCTAssertGreaterThan(rms, 0.15, "RMS \(rms)")
    }

    /// 设了 AW_AAC_DUMP_DIR 时把帧写出去，供 `m4b_from_frames` + `scripts/check-m4b.sh` 做端到端检查。
    private static func dumpIfRequested(_ frames: [Data]) {
        guard let dir = ProcessInfo.processInfo.environment["AW_AAC_DUMP_DIR"] else { return }
        let base = URL(fileURLWithPath: dir)
        try? frames.reduce(Data(), +).write(to: base.appendingPathComponent("sine.aac"))
        try? frames.map { String($0.count) }.joined(separator: "\n")
            .write(to: base.appendingPathComponent("sine.sizes"), atomically: true, encoding: .utf8)
    }
}

/// 测试用 AAC 解码：AudioConverter 反向转回 f32。
private enum AacDecoderForTests {
    static func decode(frames: [Data], sampleRate: Double, cookieASC: Data) throws -> [Float] {
        var inFormat = AudioStreamBasicDescription(
            mSampleRate: sampleRate, mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue), mBytesPerPacket: 0,
            mFramesPerPacket: 1024, mBytesPerFrame: 0, mChannelsPerFrame: 1, mBitsPerChannel: 0, mReserved: 0)
        var outFormat = AudioStreamBasicDescription(
            mSampleRate: sampleRate, mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: 4,
            mFramesPerPacket: 1, mBytesPerFrame: 4, mChannelsPerFrame: 1, mBitsPerChannel: 32, mReserved: 0)
        var converter: AudioConverterRef?
        guard AudioConverterNew(&inFormat, &outFormat, &converter) == noErr, let converter else {
            throw AacEncoderError.converter(-1)
        }
        defer { AudioConverterDispose(converter) }
        let state = DecodeState(frames: frames)
        var out: [Float] = []
        let capacity = 4096
        var buffer = [Float](repeating: 0, count: capacity)
        while true {
            var packets = UInt32(capacity)
            let status = buffer.withUnsafeMutableBytes { raw -> OSStatus in
                var list = AudioBufferList(
                    mNumberBuffers: 1,
                    mBuffers: AudioBuffer(mNumberChannels: 1, mDataByteSize: UInt32(raw.count), mData: raw.baseAddress))
                return AudioConverterFillComplexBuffer(
                    converter, decodeInput, Unmanaged.passUnretained(state).toOpaque(), &packets, &list, nil)
            }
            out += buffer[0..<Int(packets)]
            if status != noErr || packets == 0 { break }
        }
        return out
    }

    final class DecodeState {
        let frames: [Data]
        var index = 0
        var current: UnsafeMutableRawPointer?
        let description = UnsafeMutablePointer<AudioStreamPacketDescription>.allocate(capacity: 1)
        init(frames: [Data]) { self.frames = frames }
        deinit {
            current?.deallocate()
            description.deallocate()
        }
    }

    static let decodeInput: AudioConverterComplexInputDataProc = { _, ioPackets, ioData, outDesc, userData in
        let state = Unmanaged<DecodeState>.fromOpaque(userData!).takeUnretainedValue()
        guard state.index < state.frames.count else {
            ioPackets.pointee = 0
            return noErr
        }
        let frame = state.frames[state.index]
        state.index += 1
        state.current?.deallocate()
        let ptr = UnsafeMutableRawPointer.allocate(byteCount: frame.count, alignment: 1)
        frame.copyBytes(to: ptr.assumingMemoryBound(to: UInt8.self), count: frame.count)
        state.current = ptr
        ioData.pointee.mNumberBuffers = 1
        ioData.pointee.mBuffers.mData = ptr
        ioData.pointee.mBuffers.mDataByteSize = UInt32(frame.count)
        ioData.pointee.mBuffers.mNumberChannels = 1
        state.description.pointee = AudioStreamPacketDescription(
            mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: UInt32(frame.count))
        outDesc?.pointee = state.description
        ioPackets.pointee = 1
        return noErr
    }
}
