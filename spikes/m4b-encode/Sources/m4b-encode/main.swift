// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 spike：单声道 Float32 PCM → AAC-LC 原始帧（AudioToolbox 编码）。
// 用法：m4b-encode <in.f32le> <sample_rate> <bitrate> <out.aac> <out.sizes>
// out.aac 是所有帧首尾相接；out.sizes 每行一个帧的字节数。

import AVFoundation
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let args = CommandLine.arguments
guard args.count == 6, let sampleRate = Double(args[2]), let bitrate = Int(args[3]) else {
    fail("用法：m4b-encode <in.f32le> <sample_rate> <bitrate> <out.aac> <out.sizes>")
}
guard let pcmData = FileManager.default.contents(atPath: args[1]), !pcmData.isEmpty else {
    fail("读不到 PCM 文件：\(args[1])")
}

let pcmFormat = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 1, interleaved: false)!
var aacDesc = AudioStreamBasicDescription(
    mSampleRate: sampleRate, mFormatID: kAudioFormatMPEG4AAC, mFormatFlags: 0, mBytesPerPacket: 0,
    mFramesPerPacket: 1024, mBytesPerFrame: 0, mChannelsPerFrame: 1, mBitsPerChannel: 0, mReserved: 0)
let aacFormat = AVAudioFormat(streamDescription: &aacDesc)!
guard let converter = AVAudioConverter(from: pcmFormat, to: aacFormat) else { fail("无法创建 AAC 编码器") }
converter.bitRate = bitrate

let totalFrames = pcmData.count / MemoryLayout<Float>.size
let input = AVAudioPCMBuffer(pcmFormat: pcmFormat, frameCapacity: AVAudioFrameCount(totalFrames))!
input.frameLength = AVAudioFrameCount(totalFrames)
pcmData.withUnsafeBytes { raw in
    _ = raw.copyBytes(to: UnsafeMutableRawBufferPointer(start: input.floatChannelData![0], count: pcmData.count))
}

var fed = false
var aac = Data()
var sizes: [Int] = []
let output = AVAudioCompressedBuffer(format: aacFormat, packetCapacity: 64, maximumPacketSize: converter.maximumOutputPacketSize)
while true {
    var error: NSError?
    let status = converter.convert(to: output, error: &error) { _, outStatus in
        if fed {
            outStatus.pointee = .endOfStream
            return nil
        }
        fed = true
        outStatus.pointee = .haveData
        return input
    }
    if status == .error { fail("编码失败：\(error?.localizedDescription ?? "未知错误")") }
    let descs = UnsafeBufferPointer(start: output.packetDescriptions, count: Int(output.packetCount))
    for d in descs {
        let start = output.data.advanced(by: Int(d.mStartOffset))
        aac.append(start.assumingMemoryBound(to: UInt8.self), count: Int(d.mDataByteSize))
        sizes.append(Int(d.mDataByteSize))
    }
    if status == .endOfStream || (status == .inputRanDry && output.packetCount == 0) { break }
}

try! aac.write(to: URL(fileURLWithPath: args[4]))
try! sizes.map(String.init).joined(separator: "\n").write(toFile: args[5], atomically: true, encoding: .utf8)
print("frames=\(sizes.count) bytes=\(aac.count) seconds=\(Double(totalFrames) / sampleRate)")
