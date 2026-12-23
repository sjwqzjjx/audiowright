// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AudioToolbox
import Foundation

enum AacEncoderError: Error, Equatable {
    case unsupportedFormat(sampleRate: Double, channels: Int)
    case converter(OSStatus)
    case missingAudioSpecificConfig
    case incompleteFrame
    case finished
}

/// f32 PCM（交错）→ AAC-LC 原始帧（无 ADTS 头，每帧 1024 个采样），用 AudioToolbox 的 AudioConverter。
///
/// 增量使用：`encode` 可以多次调用，返回已经产出的帧（可能为空）；`finish` 冲出剩余帧。
/// 编码器自带前导（priming，AudioToolbox 的 AAC-LC 是 2112 个样本），所以帧数比
/// `ceil(样本数 / 1024)` 多两三帧。前导数从 `kAudioConverterPrimeInfo` 读出（`primingSamples`），
/// 喂进去的 PCM 帧数累计在 `inputFrameCount`；两者交给 M4bWriter 写 `elst` / `iTunSMPB`，
/// 播放器据此跳过前导、去掉尾部补齐，展示时间轴就是 PCM 时间轴。
/// 不是线程安全的：一个实例只在一个任务里用。
final class AacEncoder {
    static let samplesPerFrame = 1024
    /// MPEG-4 标准采样率（AudioSpecificConfig 能表示的那些）。
    private static let supportedSampleRates: Set<Double> = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    ]
    /// 输入回调用来表示“现在没有更多输入，等下次 encode”的自定义状态码（'more'）。
    private static let needMoreInput: OSStatus = 0x6D6F_7265
    /// 每次 FillComplexBuffer 最多要多少帧。
    private static let packetsPerFill = 16

    let sampleRate: Double
    let channels: Int
    /// 2 字节的 AudioSpecificConfig，交给 M4bWriter 写进 esds。
    let audioSpecificConfig: Data
    /// 编码器在输出开头插入的前导样本数（每声道）。
    let primingSamples: Int
    /// 已经喂进来的 PCM 帧数（每声道），也就是解码后去掉前导和尾部补齐的有效样本数。
    private(set) var inputFrameCount = 0

    private let converter: AudioConverterRef
    private let maxPacketSize: Int
    /// 还没交给编码器的样本（交错），`pendingStart` 之前的已经交出去了。
    private var pending: [Float] = []
    private var pendingStart = 0
    /// 交给编码器的那块样本；指针要在下一次回调前一直有效，所以自己管理内存。
    private var feed: UnsafeMutablePointer<Float>?
    private var feedCapacity = 0
    private var inputEnded = false
    private var isFinished = false

    init(sampleRate: Double, channels: Int = 1, bitrateKbps: Int) throws {
        guard Self.supportedSampleRates.contains(sampleRate), (1...2).contains(channels) else {
            throw AacEncoderError.unsupportedFormat(sampleRate: sampleRate, channels: channels)
        }
        self.sampleRate = sampleRate
        self.channels = channels
        let created = try Self.makeConverter(sampleRate: sampleRate, channels: channels)
        do {
            try Self.setBitrate(created, kbps: bitrateKbps)
            maxPacketSize = try Self.maximumPacketSize(created)
            audioSpecificConfig = try Self.readAudioSpecificConfig(created)
            primingSamples = try Self.leadingFrames(created)
        } catch {
            AudioConverterDispose(created)
            throw error
        }
        converter = created
    }

    deinit {
        AudioConverterDispose(converter)
        feed?.deallocate()
    }

    /// 喂一块 PCM（交错 f32），返回这次产出的帧。
    func encode(_ pcm: [Float]) throws -> [Data] {
        guard !isFinished else { throw AacEncoderError.finished }
        guard pcm.count.isMultiple(of: channels) else { throw AacEncoderError.incompleteFrame }
        pending.append(contentsOf: pcm)
        inputFrameCount += pcm.count / channels
        let frames = try drain()
        compactPending()
        return frames
    }

    /// 输入结束，冲出编码器里剩下的帧。之后不能再调用 `encode`。
    func finish() throws -> [Data] {
        guard !isFinished else { throw AacEncoderError.finished }
        inputEnded = true
        defer { isFinished = true }
        let frames = try drain()
        pending = []
        pendingStart = 0
        return frames
    }

    // MARK: - 编码循环

    private func drain() throws -> [Data] {
        let capacity = maxPacketSize * Self.packetsPerFill
        let out = UnsafeMutableRawPointer.allocate(byteCount: capacity, alignment: 16)
        defer { out.deallocate() }
        var descriptions = [AudioStreamPacketDescription](repeating: .init(), count: Self.packetsPerFill)
        var frames: [Data] = []
        while true {
            var packets = UInt32(Self.packetsPerFill)
            var list = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(
                    mNumberChannels: UInt32(channels), mDataByteSize: UInt32(capacity), mData: out))
            let status = descriptions.withUnsafeMutableBufferPointer { descs in
                AudioConverterFillComplexBuffer(
                    converter, aacEncoderInput, Unmanaged.passUnretained(self).toOpaque(),
                    &packets, &list, descs.baseAddress)
            }
            for d in descriptions.prefix(Int(packets)) {
                frames.append(Data(bytes: out + Int(d.mStartOffset), count: Int(d.mDataByteSize)))
            }
            if status == Self.needMoreInput { return frames }
            guard status == noErr else { throw AacEncoderError.converter(status) }
            if packets == 0 { return frames }  // 已到流结束
        }
    }

    /// 输入回调：把待编码的样本交给编码器。
    fileprivate func provideInput(
        _ packetCount: UnsafeMutablePointer<UInt32>, _ data: UnsafeMutablePointer<AudioBufferList>
    ) -> OSStatus {
        let availableFrames = (pending.count - pendingStart) / channels
        guard availableFrames > 0 else {
            packetCount.pointee = 0
            return inputEnded ? noErr : Self.needMoreInput
        }
        let frameCount = min(Int(packetCount.pointee), availableFrames)
        let sampleCount = frameCount * channels
        ensureFeedCapacity(sampleCount)
        guard let feed else { return Self.needMoreInput }
        pending.withUnsafeBufferPointer { src in
            feed.update(from: src.baseAddress! + pendingStart, count: sampleCount)
        }
        pendingStart += sampleCount
        data.pointee.mNumberBuffers = 1
        data.pointee.mBuffers.mData = UnsafeMutableRawPointer(feed)
        data.pointee.mBuffers.mDataByteSize = UInt32(sampleCount * MemoryLayout<Float>.size)
        data.pointee.mBuffers.mNumberChannels = UInt32(channels)
        packetCount.pointee = UInt32(frameCount)
        return noErr
    }

    private func ensureFeedCapacity(_ count: Int) {
        guard count > feedCapacity else { return }
        feed?.deallocate()
        feed = UnsafeMutablePointer<Float>.allocate(capacity: count)
        feedCapacity = count
    }

    private func compactPending() {
        guard pendingStart > 0 else { return }
        pending.removeFirst(pendingStart)
        pendingStart = 0
    }

    // MARK: - 属性

    /// f32 交错 PCM → AAC-LC 的 AudioConverter（调用方负责 Dispose）。
    private static func makeConverter(sampleRate: Double, channels: Int) throws -> AudioConverterRef {
        let bytesPerFrame = UInt32(MemoryLayout<Float>.size * channels)
        var input = AudioStreamBasicDescription(
            mSampleRate: sampleRate, mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: bytesPerFrame, mFramesPerPacket: 1, mBytesPerFrame: bytesPerFrame,
            mChannelsPerFrame: UInt32(channels), mBitsPerChannel: 32, mReserved: 0)
        var output = AudioStreamBasicDescription(
            mSampleRate: sampleRate, mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue), mBytesPerPacket: 0,
            mFramesPerPacket: UInt32(samplesPerFrame), mBytesPerFrame: 0,
            mChannelsPerFrame: UInt32(channels), mBitsPerChannel: 0, mReserved: 0)
        var created: AudioConverterRef?
        let status = AudioConverterNew(&input, &output, &created)
        guard status == noErr, let created else { throw AacEncoderError.converter(status) }
        return created
    }

    /// 编码器在这个采样率和声道下接受的码率（kbps，升序；查不到时为空）。
    /// 用 `kAudioConverterApplicableEncodeBitRates` 查：例如 24 kHz 单声道最高只到 64 kbps。
    static func availableBitratesKbps(sampleRate: Double, channels: Int) -> [UInt32] {
        guard supportedSampleRates.contains(sampleRate), (1...2).contains(channels),
              let converter = try? makeConverter(sampleRate: sampleRate, channels: channels) else { return [] }
        defer { AudioConverterDispose(converter) }
        var size = UInt32(0)
        guard AudioConverterGetPropertyInfo(converter, kAudioConverterApplicableEncodeBitRates, &size, nil) == noErr,
              size > 0 else { return [] }
        var ranges = [AudioValueRange](repeating: .init(), count: Int(size) / MemoryLayout<AudioValueRange>.size)
        guard AudioConverterGetProperty(converter, kAudioConverterApplicableEncodeBitRates, &size, &ranges) == noErr
        else { return [] }
        // 返回的是一个个离散值（最小 = 最大），末尾有补零的空项
        let kbps = ranges.flatMap { [$0.mMinimum, $0.mMaximum] }.filter { $0 > 0 }.map { UInt32($0 / 1000) }
        return Array(Set(kbps)).sorted()
    }

    private static func setBitrate(_ converter: AudioConverterRef, kbps: Int) throws {
        var bitrate = UInt32(max(kbps, 1) * 1000)
        let status = AudioConverterSetProperty(
            converter, kAudioConverterEncodeBitRate, UInt32(MemoryLayout<UInt32>.size), &bitrate)
        guard status == noErr else { throw AacEncoderError.converter(status) }
    }

    private static func maximumPacketSize(_ converter: AudioConverterRef) throws -> Int {
        var size = UInt32(0)
        var propertySize = UInt32(MemoryLayout<UInt32>.size)
        let status = AudioConverterGetProperty(
            converter, kAudioConverterPropertyMaximumOutputPacketSize, &propertySize, &size)
        guard status == noErr, size > 0 else { throw AacEncoderError.converter(status) }
        return Int(size)
    }

    private static func leadingFrames(_ converter: AudioConverterRef) throws -> Int {
        var info = AudioConverterPrimeInfo()
        var size = UInt32(MemoryLayout<AudioConverterPrimeInfo>.size)
        let status = AudioConverterGetProperty(converter, kAudioConverterPrimeInfo, &size, &info)
        guard status == noErr else { throw AacEncoderError.converter(status) }
        return Int(info.leadingFrames)
    }

    private static func readAudioSpecificConfig(_ converter: AudioConverterRef) throws -> Data {
        var size = UInt32(0)
        var status = AudioConverterGetPropertyInfo(
            converter, kAudioConverterCompressionMagicCookie, &size, nil)
        guard status == noErr, size > 0 else { throw AacEncoderError.converter(status) }
        var cookie = Data(count: Int(size))
        status = cookie.withUnsafeMutableBytes { raw in
            AudioConverterGetProperty(
                converter, kAudioConverterCompressionMagicCookie, &size, raw.baseAddress!)
        }
        guard status == noErr else { throw AacEncoderError.converter(status) }
        guard let asc = audioSpecificConfig(fromCookie: cookie.prefix(Int(size))) else {
            throw AacEncoderError.missingAudioSpecificConfig
        }
        return asc
    }

    /// 从 AudioToolbox 的 magic cookie（MPEG-4 ES_Descriptor）里取出 DecoderSpecificInfo，
    /// 也就是 AudioSpecificConfig。结构：03 ES_Descriptor → 04 DecoderConfigDescriptor → 05。
    static func audioSpecificConfig(fromCookie cookie: Data) -> Data? {
        let bytes = [UInt8](cookie)
        var reader = DescriptorReader(bytes: bytes)
        return reader.findDecoderSpecificInfo()
    }
}

/// 解析 MPEG-4 描述符（tag + 可变长度）。
private struct DescriptorReader {
    let bytes: [UInt8]
    var offset = 0

    mutating func findDecoderSpecificInfo() -> Data? {
        while let (tag, length) = readHeader() {
            let bodyStart = offset
            guard bodyStart + length <= bytes.count else { return nil }
            switch tag {
            case 0x03:  // ES_Descriptor：ES_ID(2) + 标志(1)，之后是子描述符
                guard skipEsHeader(end: bodyStart + length) else { return nil }
            case 0x04:  // DecoderConfigDescriptor：固定 13 字节，之后是子描述符
                offset += 13
            case 0x05:
                return Data(bytes[bodyStart..<bodyStart + length])
            default:
                offset = bodyStart + length
            }
        }
        return nil
    }

    private mutating func readHeader() -> (UInt8, Int)? {
        guard offset < bytes.count else { return nil }
        let tag = bytes[offset]
        offset += 1
        var length = 0
        for _ in 0..<4 {
            guard offset < bytes.count else { return nil }
            let b = bytes[offset]
            offset += 1
            length = (length << 7) | Int(b & 0x7F)
            if b & 0x80 == 0 { return (tag, length) }
        }
        return nil
    }

    private mutating func skipEsHeader(end: Int) -> Bool {
        guard offset + 3 <= end else { return false }
        let flags = bytes[offset + 2]
        offset += 3
        if flags & 0x80 != 0 { offset += 2 }  // dependsOn_ES_ID
        if flags & 0x40 != 0 {  // URL
            guard offset < end else { return false }
            offset += 1 + Int(bytes[offset])
        }
        if flags & 0x20 != 0 { offset += 2 }  // OCR_ES_Id
        return offset <= end
    }
}

/// AudioConverter 的输入回调（C 函数指针，不能捕获上下文，用 userData 找回编码器）。
private func aacEncoderInput(
    _: AudioConverterRef,
    _ packetCount: UnsafeMutablePointer<UInt32>,
    _ data: UnsafeMutablePointer<AudioBufferList>,
    _: UnsafeMutablePointer<UnsafeMutablePointer<AudioStreamPacketDescription>?>?,
    _ userData: UnsafeMutableRawPointer?
) -> OSStatus {
    guard let userData else { return AacEncoderError.inputCallbackMissingContext }
    let encoder = Unmanaged<AacEncoder>.fromOpaque(userData).takeUnretainedValue()
    return encoder.provideInput(packetCount, data)
}

private extension AacEncoderError {
    /// 回调拿不到上下文（不应发生）：返回 paramErr。
    static let inputCallbackMissingContext: OSStatus = -50
}
