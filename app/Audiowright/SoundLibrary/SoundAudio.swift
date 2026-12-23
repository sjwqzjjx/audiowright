// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AudioToolbox
import Foundation

/// 项目统一使用 48 kHz，按帧交错写入小端 Float32。单声道复制到左右，保留立体声声像。
enum SoundAudio {
    struct Format {
        var rate: Double
        var channels: Int
        var frames: Int64
    }

    static func convert(_ source: URL, to destination: URL) throws -> Format {
        let output = try SoundFiles.output(destination)
        defer { try? output.close() }
        var file: ExtAudioFileRef?
        guard ExtAudioFileOpenURL(source as CFURL, &file) == noErr, let file else { throw SoundError.format }
        defer { ExtAudioFileDispose(file) }
        var original = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout.size(ofValue: original))
        guard ExtAudioFileGetProperty(file, kExtAudioFileProperty_FileDataFormat, &size, &original) == noErr,
              (1...2).contains(original.mChannelsPerFrame), original.mSampleRate > 0 else { throw SoundError.format }
        let channels = original.mChannelsPerFrame
        var client = AudioStreamBasicDescription(
            mSampleRate: 48_000, mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsPacked | kAudioFormatFlagIsFloat, mBytesPerPacket: 4 * channels,
            mFramesPerPacket: 1, mBytesPerFrame: 4 * channels, mChannelsPerFrame: channels,
            mBitsPerChannel: 32, mReserved: 0)
        guard ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, size, &client) == noErr else {
            throw SoundError.format
        }
        var buffer = [Float](repeating: 0, count: 8192 * 2)
        var total: Int64 = 0
        while true {
            try Task.checkCancellation()
            var frames: UInt32 = 8192
            let status = buffer.withUnsafeMutableBytes { ptr in
                var list = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(
                    mNumberChannels: channels, mDataByteSize: frames * channels * 4, mData: ptr.baseAddress))
                return ExtAudioFileRead(file, &frames, &list)
            }
            guard status == noErr else { throw SoundError.format }
            if frames == 0 { break }
            if channels == 1 {
                for i in (0..<Int(frames)).reversed() {
                    buffer[2 * i + 1] = buffer[i]
                    buffer[2 * i] = buffer[i]
                }
            }
            guard buffer.prefix(Int(frames) * 2).allSatisfy(\.isFinite) else { throw SoundError.format }
            try buffer.withUnsafeBytes { try output.write(contentsOf: $0.prefix(Int(frames) * 8)) }
            total += Int64(frames)
        }
        guard total > 0 else { throw SoundError.format }
        return Format(rate: original.mSampleRate, channels: Int(channels), frames: total)
    }

    /// 为系统播放器临时加 WAV 头。大文件按块复制，试听结束即删除。
    static func preview(_ asset: SoundAsset, project: URL) throws -> URL {
        try asset.validate()
        _ = try SoundFiles.folder(project, create: false)
        guard asset.frames <= (Int64(UInt32.max) - 36) / 8 else { throw SoundError.format }
        let count = UInt32(asset.frames * 8)
        let header: [UInt32] = [0x46464952, 36 + count, 0x45564157, 0x20746d66, 16,
                                0x00020003, 48_000, 384_000, 0x00200008, 0x61746164, count]
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        let file = try SoundFiles.output(url)
        do {
            try header.withUnsafeBytes { try file.write(contentsOf: $0) }
            guard try SoundFiles.digest(asset.rawURL(in: project), bytes: Int64(count), writing: file)
                    == asset.fingerprint else { throw SoundError.mismatch }
            try file.close()
            return url
        } catch {
            try? FileManager.default.removeItem(at: url)
            throw error
        }
    }
}
